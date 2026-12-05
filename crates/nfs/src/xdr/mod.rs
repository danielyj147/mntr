#[derive(Debug)]
pub struct Truncated;

#[derive(Clone)]
pub struct Decoder<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Decoder<'a> {
    pub fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, at: 0 }
    }

    pub fn u32(&mut self) -> Result<u32, Truncated> {
        let word = self.bytes.get(self.at..self.at + 4).ok_or(Truncated)?;
        self.at += 4;
        Ok(u32::from_be_bytes(word.try_into().unwrap()))
    }

    pub fn u64(&mut self) -> Result<u64, Truncated> {
        Ok((self.u32()? as u64) << 32 | self.u32()? as u64)
    }

    pub fn bool(&mut self) -> Result<bool, Truncated> {
        Ok(self.u32()? != 0)
    }

    pub fn fixed(&mut self, length: usize) -> Result<&'a [u8], Truncated> {
        let padded = length.next_multiple_of(4);
        let bytes = self.bytes.get(self.at..self.at + length).ok_or(Truncated)?;
        if self.at + padded > self.bytes.len() {
            return Err(Truncated);
        }
        self.at += padded;
        Ok(bytes)
    }

    pub fn opaque(&mut self, limit: usize) -> Result<&'a [u8], Truncated> {
        let length = self.u32()? as usize;
        if length > limit {
            return Err(Truncated);
        }
        self.fixed(length)
    }

    pub fn string(&mut self, limit: usize) -> Result<String, Truncated> {
        Ok(String::from_utf8_lossy(self.opaque(limit)?).into_owned())
    }

    pub fn rest(&self) -> &'a [u8] {
        &self.bytes[self.at..]
    }
}

#[derive(Default)]
pub struct Encoder {
    pub bytes: Vec<u8>,
}

impl Encoder {
    pub fn u32(&mut self, value: u32) -> &mut Self {
        self.bytes.extend_from_slice(&value.to_be_bytes());
        self
    }

    pub fn u64(&mut self, value: u64) -> &mut Self {
        self.bytes.extend_from_slice(&value.to_be_bytes());
        self
    }

    pub fn bool(&mut self, value: bool) -> &mut Self {
        self.u32(value as u32)
    }

    pub fn fixed(&mut self, bytes: &[u8]) -> &mut Self {
        self.bytes.extend_from_slice(bytes);
        self.bytes.resize(self.bytes.len().next_multiple_of(4), 0);
        self
    }

    pub fn opaque(&mut self, bytes: &[u8]) -> &mut Self {
        self.u32(bytes.len() as u32);
        self.fixed(bytes)
    }

    pub fn string(&mut self, text: &str) -> &mut Self {
        self.opaque(text.as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_padded_opaque_and_hyper() {
        let mut out = Encoder::default();
        out.u32(7).u64(0x0102_0304_0506_0708).opaque(b"abcde").bool(true);
        assert_eq!(out.bytes.len(), 4 + 8 + 4 + 8 + 4);
        let mut input = Decoder::new(&out.bytes);
        assert_eq!(input.u32().unwrap(), 7);
        assert_eq!(input.u64().unwrap(), 0x0102_0304_0506_0708);
        assert_eq!(input.opaque(16).unwrap(), b"abcde");
        assert!(input.bool().unwrap());
        assert!(input.u32().is_err());
    }
}
