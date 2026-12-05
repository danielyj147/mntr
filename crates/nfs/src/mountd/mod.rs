use crate::handles;
use crate::nfs3::Context;
use crate::rpc::Outcome;
use crate::xdr::{Decoder, Encoder};

pub const PROGRAM: u32 = 100005;
pub const VERSION: u32 = 3;
const AUTH_SYS: u32 = 1;
const EXPORTED: &str = "/";
const MNT3ERR_ACCES: u32 = 13;

pub fn dispatch(context: &Context, procedure: u32, mut arguments: Decoder<'_>) -> Outcome {
    let mut out = Encoder::default();
    match procedure {
        0 => {}
        3 | 4 => context.released.fire(),
        1 => {
            let Ok(export) = arguments.string(1024) else { return Outcome::GarbageArguments };
            if !context.admission.admits(&export) {
                out.u32(MNT3ERR_ACCES);
                return Outcome::Success(out);
            }
            let root = match context.fs.root() {
                Ok(root) => root,
                Err(_) => {
                    out.u32(crate::nfs3::IO);
                    return Outcome::Success(out);
                }
            };
            let handle: [u8; handles::LENGTH] = context.handles.encode(root);
            out.u32(0).opaque(&handle).u32(1).u32(AUTH_SYS);
        }
        2 => {
            out.bool(false);
        }
        5 => {
            out.bool(true).string(EXPORTED).bool(false).bool(false);
        }
        _ => return Outcome::ProcedureUnavailable,
    }
    Outcome::Success(out)
}
