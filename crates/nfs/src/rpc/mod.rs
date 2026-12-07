use std::io::{self, Read, Write};

use crate::xdr::{Decoder, Encoder, Truncated};

const RPC_VERSION: u32 = 2;
const CALL: u32 = 0;
const REPLY: u32 = 1;
const MSG_ACCEPTED: u32 = 0;
const MSG_DENIED: u32 = 1;
const RPC_MISMATCH: u32 = 0;
const AUTH_NONE: u32 = 0;
const AUTH_SYS: u32 = 1;
const LAST_FRAGMENT: u32 = 0x8000_0000;
const LARGEST_RECORD: usize = 4 << 20;

#[derive(Debug, Clone, Copy, Default)]
pub struct Credentials {
    pub uid: u32,
    pub gid: u32,
}

pub struct Call<'a> {
    pub xid: u32,
    pub program: u32,
    pub version: u32,
    pub procedure: u32,
    pub credentials: Credentials,
    pub arguments: Decoder<'a>,
}

pub enum Outcome {
    Success(Encoder),
    ProgramUnavailable,
    ProgramMismatch { low: u32, high: u32 },
    ProcedureUnavailable,
    GarbageArguments,
    SystemError,
}

pub enum Parsed<'a> {
    Call(Call<'a>),
    WrongRpcVersion { xid: u32 },
}

pub fn parse_call(message: &[u8]) -> Result<Parsed<'_>, Truncated> {
    let mut input = Decoder::new(message);
    let xid = input.u32()?;
    if input.u32()? != CALL {
        return Err(Truncated);
    }
    if input.u32()? != RPC_VERSION {
        return Ok(Parsed::WrongRpcVersion { xid });
    }
    let (program, version, procedure) = (input.u32()?, input.u32()?, input.u32()?);
    let flavor = input.u32()?;
    let body = input.opaque(400)?;
    let credentials = match flavor {
        AUTH_SYS => auth_sys(body)?,
        _ => Credentials::default(),
    };
    input.u32()?;
    input.opaque(400)?;
    let arguments = Decoder::new(input.rest());
    Ok(Parsed::Call(Call { xid, program, version, procedure, credentials, arguments }))
}

fn auth_sys(body: &[u8]) -> Result<Credentials, Truncated> {
    let mut input = Decoder::new(body);
    input.u32()?;
    input.opaque(255)?;
    Ok(Credentials { uid: input.u32()?, gid: input.u32()? })
}

pub fn reply(xid: u32, outcome: Outcome) -> Vec<u8> {
    let mut out = Encoder::default();
    out.u32(xid).u32(REPLY).u32(MSG_ACCEPTED).u32(AUTH_NONE).u32(0);
    match outcome {
        Outcome::Success(results) => {
            out.u32(0);
            out.bytes.extend_from_slice(&results.bytes);
        }
        Outcome::ProgramUnavailable => {
            out.u32(1);
        }
        Outcome::ProgramMismatch { low, high } => {
            out.u32(2).u32(low).u32(high);
        }
        Outcome::ProcedureUnavailable => {
            out.u32(3);
        }
        Outcome::GarbageArguments => {
            out.u32(4);
        }
        Outcome::SystemError => {
            out.u32(5);
        }
    }
    out.bytes
}

pub fn rpc_version_mismatch(xid: u32) -> Vec<u8> {
    let mut out = Encoder::default();
    out.u32(xid).u32(REPLY).u32(MSG_DENIED).u32(RPC_MISMATCH).u32(RPC_VERSION).u32(RPC_VERSION);
    out.bytes
}

pub fn read_record(stream: &mut impl Read) -> io::Result<Option<Vec<u8>>> {
    let mut record = Vec::new();
    loop {
        let mut header = [0u8; 4];
        match stream.read_exact(&mut header) {
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof && record.is_empty() => return Ok(None),
            other => other?,
        }
        let marker = u32::from_be_bytes(header);
        let length = (marker & !LAST_FRAGMENT) as usize;
        if record.len() + length > LARGEST_RECORD {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "RPC record larger than 4 MiB"));
        }
        let start = record.len();
        record.resize(start + length, 0);
        stream.read_exact(&mut record[start..])?;
        if marker & LAST_FRAGMENT != 0 {
            return Ok(Some(record));
        }
    }
}

pub fn write_record(stream: &mut impl Write, payload: &[u8]) -> io::Result<()> {
    let mut framed = Vec::with_capacity(payload.len() + 4);
    framed.extend_from_slice(&(LAST_FRAGMENT | payload.len() as u32).to_be_bytes());
    framed.extend_from_slice(payload);
    stream.write_all(&framed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call_with_auth_sys(uid: u32, gid: u32) -> Vec<u8> {
        let mut credentials = Encoder::default();
        credentials.u32(1).string("host").u32(uid).u32(gid).u32(0);
        let mut out = Encoder::default();
        out.u32(42).u32(CALL).u32(2).u32(100003).u32(3).u32(1);
        out.u32(AUTH_SYS).opaque(&credentials.bytes).u32(AUTH_NONE).u32(0);
        out.u32(0xdead_beef);
        out.bytes
    }

    #[test]
    fn parses_auth_sys_call_and_arguments() {
        let message = call_with_auth_sys(501, 20);
        let Ok(Parsed::Call(mut call)) = parse_call(&message) else { panic!("not parsed") };
        assert_eq!((call.xid, call.program, call.version, call.procedure), (42, 100003, 3, 1));
        assert_eq!((call.credentials.uid, call.credentials.gid), (501, 20));
        assert_eq!(call.arguments.u32().unwrap(), 0xdead_beef);
    }

    #[test]
    fn system_error_is_an_accepted_reply_with_status_five() {
        let words: Vec<u32> = reply(9, Outcome::SystemError).chunks(4).map(|w| u32::from_be_bytes(w.try_into().unwrap())).collect();
        assert_eq!(words, [9, REPLY, MSG_ACCEPTED, AUTH_NONE, 0, 5]);
    }

    #[test]
    fn reassembles_fragments() {
        let mut wire = Vec::new();
        wire.extend_from_slice(&3u32.to_be_bytes());
        wire.extend_from_slice(b"abc");
        wire.extend_from_slice(&(LAST_FRAGMENT | 2).to_be_bytes());
        wire.extend_from_slice(b"de");
        let mut reader = io::Cursor::new(wire);
        assert_eq!(read_record(&mut reader).unwrap().unwrap(), b"abcde");
        assert!(read_record(&mut reader).unwrap().is_none());
    }
}
