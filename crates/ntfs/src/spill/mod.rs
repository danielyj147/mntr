use crate::Volume;
use crate::attribute_list::{encode, order};
use crate::data::{Run, StreamLayout};
use crate::error::{Error, Result};
use crate::mft::{Attribute, AttributeListEntry, AttributeType, Extent, FileRecord, FileReference, RecordFlags, non_resident_attribute};

#[derive(Clone)]
struct Piece {
    home: usize,
    lowest_vcn: u64,
    end_vcn: u64,
    instance: u16,
}

struct Stream<'a> {
    kind: AttributeType,
    name: &'a [u16],
    layout: &'a StreamLayout,
}

impl Volume {
    pub(crate) fn store_stream(&self, records: Vec<FileRecord>, kind: AttributeType, name: &[u16], layout: &StreamLayout) -> Result<()> {
        let stream = Stream { kind, name, layout };
        let pieces = pieces_of(&records, kind, name)?;
        if let [only] = &pieces[..]
            && only.home == 0
        {
            let mut attempt = records[0].clone();
            let slot = attempt.slot(kind, name)?.ok_or(Error::NotFound)?;
            return match attempt.replace_attribute(&slot, piece_attribute(&stream, 0, &layout.runs)) {
                Ok(()) => self.write_record(&attempt),
                Err(Error::NoSpace(_)) => self.spill(records, &stream),
                Err(e) => Err(e),
            };
        }
        let old_end = pieces.last().map_or(0, |p| p.end_vcn);
        let new_end = layout.cluster_count();
        if new_end >= old_end { self.grow_spread(records, pieces, &stream, old_end) } else { self.shrink_spread(records, pieces, &stream) }
    }

    pub(crate) fn drop_stream(&self, inode: crate::volume::Inode, kind: AttributeType, name: &[u16]) -> Result<()> {
        let mut records = vec![inode.base];
        records.extend(inode.extensions);
        let all = pieces_of_any(&records, kind, name)?;
        if all.is_empty() {
            return Err(Error::NotFound);
        }
        let listed = records[0].slot(AttributeType::ATTRIBUTE_LIST, &[])?.is_some();
        let unlisted: Vec<(FileReference, u16, AttributeType)> = all.iter().map(|p| (records[p.home].reference(), p.instance, kind)).collect();
        for piece in all.iter().filter(|p| p.home == 0) {
            let slot = piece_slot_of(&records[0], kind, name, piece.instance)?;
            records[0].remove_attribute(&slot)?;
        }
        if listed {
            self.update_list(&mut records[0], &unlisted, &[])?;
        }
        self.rely_on(&records)?;
        self.write_record(&records[0])?;
        if all.iter().any(|p| p.home != 0) {
            self.barrier();
        }
        self.strip_extensions(&mut records, all.iter().filter(|p| p.home != 0), kind, name)
    }

    fn strip_extensions<'p>(&self, records: &mut [FileRecord], pieces: impl Iterator<Item = &'p Piece>, kind: AttributeType, name: &[u16]) -> Result<()> {
        for piece in pieces {
            let record = &mut records[piece.home];
            let slot = piece_slot_of(record, kind, name, piece.instance)?;
            record.remove_attribute(&slot)?;
            if record.slots()?.is_empty() {
                self.release_record(record)?;
            } else {
                self.write_record(record)?;
            }
        }
        Ok(())
    }

    fn spill(&self, mut records: Vec<FileRecord>, stream: &Stream) -> Result<()> {
        let entries = self.new_pieces(records[0].reference(), stream, &stream.layout.runs)?;
        let base = &mut records[0];
        let slot = base.slot(stream.kind, stream.name)?.ok_or(Error::NotFound)?;
        let instance = crate::disk::le16(base.bytes(), slot.offset + 0x0E)?;
        base.remove_attribute(&slot)?;
        if base.slot(AttributeType::ATTRIBUTE_LIST, &[])?.is_some() {
            self.update_list(base, &[(base.reference(), instance, stream.kind)], &entries)?;
        } else {
            let mut listed = base_entries(base)?;
            listed.extend(entries);
            listed.sort_by(|a, b| order(&self.upcase, a, b));
            self.store_list(base, &encode(&listed))?;
        }
        self.rely_on(&records)?;
        self.write_record(&records[0])
    }

    fn grow_spread(&self, mut records: Vec<FileRecord>, pieces: Vec<Piece>, stream: &Stream, old_end: u64) -> Result<()> {
        let new_end = stream.layout.cluster_count();
        let last = pieces.last().cloned().ok_or(Error::NotFound)?;
        let mut reach = last.end_vcn;
        let mut extended = None;
        for candidate in candidate_ends(&stream.layout.runs, old_end, new_end) {
            let runs = slice(&stream.layout.runs, last.lowest_vcn, candidate);
            let attribute = lengthened(stream, &records[last.home], &last, &runs)?;
            let mut attempt = records[last.home].clone();
            let slot = piece_slot(&attempt, stream, last.instance)?;
            if attempt.replace_attribute(&slot, attribute).is_err() {
                break;
            }
            reach = candidate;
            extended = Some(attempt);
        }
        let tail = slice(&stream.layout.runs, reach, new_end);
        let entries = match tail.is_empty() {
            true => Vec::new(),
            false => self.new_pieces(records[0].reference(), stream, &tail)?,
        };
        if let Some(record) = extended {
            records[last.home] = record;
            self.rely_on(&records)?;
            self.write_record(&records[last.home])?;
            self.barrier();
        }
        if !entries.is_empty() {
            self.update_list(&mut records[0], &[], &entries)?;
            self.rely_on(&records)?;
            self.write_record(&records[0])?;
            self.barrier();
        }
        self.store_sizes(&mut records, &pieces[0], stream)
    }

    fn shrink_spread(&self, mut records: Vec<FileRecord>, pieces: Vec<Piece>, stream: &Stream) -> Result<()> {
        let new_end = stream.layout.cluster_count();
        self.store_sizes(&mut records, &pieces[0], stream)?;
        self.barrier();
        let survives = |index: usize, piece: &Piece| index == 0 || piece.lowest_vcn < new_end;
        let kept: Vec<Piece> = pieces.iter().enumerate().filter(|(i, p)| survives(*i, p)).map(|(_, p)| p.clone()).collect();
        let dropped: Vec<Piece> = pieces.iter().enumerate().filter(|(i, p)| !survives(*i, p)).map(|(_, p)| p.clone()).collect();
        if !dropped.is_empty() {
            let unlisted: Vec<(FileReference, u16, AttributeType)> = dropped.iter().map(|p| (records[p.home].reference(), p.instance, stream.kind)).collect();
            for piece in dropped.iter().filter(|p| p.home == 0) {
                let slot = piece_slot(&records[0], stream, piece.instance)?;
                records[0].remove_attribute(&slot)?;
            }
            self.update_list(&mut records[0], &unlisted, &[])?;
            self.rely_on(&records)?;
            self.write_record(&records[0])?;
            self.barrier();
        }
        let last = kept.last().cloned().ok_or(Error::NotFound)?;
        if last.end_vcn > new_end {
            let runs = slice(&stream.layout.runs, last.lowest_vcn, new_end);
            let attribute = if last.lowest_vcn == 0 { piece_attribute(stream, 0, &runs) } else { bare_piece(stream, last.lowest_vcn, &runs) };
            let slot = piece_slot(&records[last.home], stream, last.instance)?;
            records[last.home].replace_attribute(&slot, attribute)?;
            self.rely_on(&records)?;
            self.write_record(&records[last.home])?;
            self.barrier();
        }
        self.strip_extensions(&mut records, dropped.iter().filter(|p| p.home != 0), stream.kind, stream.name)
    }

    fn store_sizes(&self, records: &mut [FileRecord], first: &Piece, stream: &Stream) -> Result<()> {
        let record = &records[first.home];
        let slot = piece_slot(record, stream, first.instance)?;
        let current = Attribute::parse(&record.bytes()[slot.offset..slot.offset + slot.length])?.non_resident()?;
        let attribute = non_resident_attribute(
            stream.kind,
            stream.name,
            &Extent { lowest_vcn: 0, runs: &current.runs, allocated_size: stream.layout.allocated_size, data_size: stream.layout.data_size, initialized_size: stream.layout.initialized_size },
        );
        let record = &mut records[first.home];
        record.replace_attribute(&slot, attribute)?;
        self.rely_on(records)?;
        self.write_record(&records[first.home])
    }

    fn new_pieces(&self, base: crate::mft::FileReference, stream: &Stream, runs: &[Run]) -> Result<Vec<AttributeListEntry>> {
        let chunks = self.pack(stream, runs)?;
        let mut extensions = Vec::new();
        for _ in &chunks {
            extensions.push(self.allocate_record()?);
        }
        self.barrier();
        let mut entries = Vec::new();
        for (mut extension, chunk) in extensions.into_iter().zip(chunks) {
            extension.set_base(base);
            extension.set_flags(RecordFlags::IN_USE);
            let lowest_vcn = chunk[0].vcn;
            let attribute = if lowest_vcn == 0 { piece_attribute(stream, 0, &chunk) } else { bare_piece(stream, lowest_vcn, &chunk) };
            let instance = extension.insert_attribute(&self.upcase, attribute)?;
            self.write_record(&extension)?;
            entries.push(AttributeListEntry { kind: stream.kind, name: stream.name.to_vec(), lowest_vcn, record: extension.reference(), instance });
        }
        self.barrier();
        Ok(entries)
    }

    fn pack(&self, stream: &Stream, runs: &[Run]) -> Result<Vec<Vec<Run>>> {
        let room = FileRecord::blank(0, self.record_size() as usize, 1).free_bytes();
        let mut chunks: Vec<Vec<Run>> = Vec::new();
        let mut current: Vec<Run> = Vec::new();
        for run in runs {
            current.push(*run);
            if bare_piece(stream, current[0].vcn, &current).len() > room {
                let overflow = current.pop().expect("just pushed");
                if current.is_empty() {
                    return Err(Error::TooLarge("a single run does not fit in an extension record".into()));
                }
                chunks.push(std::mem::take(&mut current));
                current.push(overflow);
            }
        }
        if !current.is_empty() {
            chunks.push(current);
        }
        Ok(chunks)
    }

    fn rely_on(&self, records: &[FileRecord]) -> Result<()> {
        for record in records {
            for (offset, length) in self.record_extents(record.number)? {
                self.disk.depend_on(offset, length);
            }
        }
        Ok(())
    }
}

fn pieces_of(records: &[FileRecord], kind: AttributeType, name: &[u16]) -> Result<Vec<Piece>> {
    let pieces = pieces_of_any(records, kind, name)?;
    if pieces.iter().any(|p| p.end_vcn == u64::MAX) {
        return Err(Error::Unsupported(format!("record {}: the stream has a resident piece", records[0].number)));
    }
    Ok(pieces)
}

fn pieces_of_any(records: &[FileRecord], kind: AttributeType, name: &[u16]) -> Result<Vec<Piece>> {
    let mut pieces = Vec::new();
    for (home, record) in records.iter().enumerate() {
        for attribute in record.attributes() {
            let attribute = attribute?;
            if attribute.kind() != kind || attribute.name_units() != name {
                continue;
            }
            let piece = match attribute.is_resident() {
                true => Piece { home, lowest_vcn: 0, end_vcn: u64::MAX, instance: attribute.instance() },
                false => {
                    let extent = attribute.non_resident()?;
                    Piece { home, lowest_vcn: extent.lowest_vcn, end_vcn: extent.highest_vcn.wrapping_add(1), instance: attribute.instance() }
                }
            };
            pieces.push(piece);
        }
    }
    pieces.sort_by_key(|p| p.lowest_vcn);
    Ok(pieces)
}

fn piece_slot(record: &FileRecord, stream: &Stream, instance: u16) -> Result<crate::mft::Slot> {
    piece_slot_of(record, stream.kind, stream.name, instance)
}

fn piece_slot_of(record: &FileRecord, kind: AttributeType, name: &[u16], instance: u16) -> Result<crate::mft::Slot> {
    record.slots()?.into_iter().find(|s| s.kind == kind && s.name == name && crate::disk::le16(record.bytes(), s.offset + 0x0E).is_ok_and(|i| i == instance)).ok_or(Error::NotFound)
}

fn piece_attribute(stream: &Stream, lowest_vcn: u64, runs: &[Run]) -> Vec<u8> {
    let layout = stream.layout;
    non_resident_attribute(stream.kind, stream.name, &Extent { lowest_vcn, runs, allocated_size: layout.allocated_size, data_size: layout.data_size, initialized_size: layout.initialized_size })
}

fn bare_piece(stream: &Stream, lowest_vcn: u64, runs: &[Run]) -> Vec<u8> {
    non_resident_attribute(stream.kind, stream.name, &Extent { lowest_vcn, runs, allocated_size: 0, data_size: 0, initialized_size: 0 })
}

fn lengthened(stream: &Stream, home: &FileRecord, piece: &Piece, runs: &[Run]) -> Result<Vec<u8>> {
    if piece.lowest_vcn != 0 {
        return Ok(bare_piece(stream, piece.lowest_vcn, runs));
    }
    let slot = piece_slot(home, stream, piece.instance)?;
    let current = Attribute::parse(&home.bytes()[slot.offset..slot.offset + slot.length])?.non_resident()?;
    Ok(non_resident_attribute(
        stream.kind,
        stream.name,
        &Extent { lowest_vcn: 0, runs, allocated_size: current.allocated_size, data_size: current.data_size, initialized_size: current.initialized_size },
    ))
}

fn candidate_ends(runs: &[Run], from: u64, to: u64) -> Vec<u64> {
    let mut ends: Vec<u64> = runs.iter().map(|r| r.vcn + r.length).filter(|&end| end > from && end <= to).collect();
    if !ends.contains(&to) && to > from {
        ends.push(to);
    }
    ends.sort_unstable();
    ends
}

fn slice(runs: &[Run], from: u64, to: u64) -> Vec<Run> {
    runs.iter()
        .filter_map(|r| {
            let start = r.vcn.max(from);
            let end = (r.vcn + r.length).min(to);
            (start < end).then(|| Run { vcn: start, lcn: r.lcn.map(|l| l + (start - r.vcn)), length: end - start })
        })
        .collect()
}

fn base_entries(base: &FileRecord) -> Result<Vec<AttributeListEntry>> {
    let mut entries = Vec::new();
    for attribute in base.attributes() {
        let attribute = attribute?;
        let lowest_vcn = if attribute.is_resident() { 0 } else { attribute.non_resident()?.lowest_vcn };
        entries.push(AttributeListEntry { kind: attribute.kind(), name: attribute.name_units(), lowest_vcn, record: base.reference(), instance: attribute.instance() });
    }
    Ok(entries)
}
