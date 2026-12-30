//! `ram_file_drv`: the driver of BEAM behind `file:open(Data, [ram])`. The numbers
//! are those of `ram_file.erl`.

use super::*;

const READ: u32 = 1;
const WRITE: u32 = 2;

/// BEAM keeps sizes and positions in a signed 32-bit integer.
const MAX_SIZE: i64 = i32::MAX as i64;

#[derive(Default)]
pub(crate) struct RamFile {
    /// 0 until the open command.
    mode: u32,
    data: Vec<u8>,
    position: usize,
}

pub(crate) enum Reply {
    Ok,
    Number(u32),
    Data(Vec<u8>),
    Error(&'static [u8]),
}

impl Reply {
    pub(crate) fn size(&self) -> usize {
        match self {
            Reply::Ok => 1,
            Reply::Number(_) => 5,
            Reply::Data(data) => 5 + data.len(),
            Reply::Error(name) => 1 + name.len(),
        }
    }

    /// The bytes of the driver: a list, and the data as its tail.
    pub(crate) fn promote(self, ctx: &mut ProcCtx, binary: bool) -> Promoted {
        match self {
            Reply::Ok => shared_byte_list(ctx, &[0]),
            Reply::Number(n) => {
                let [a, b, c, d] = n.to_be_bytes();
                shared_byte_list(ctx, &[3, a, b, c, d])
            }
            Reply::Data(data) => {
                let tail = match binary {
                    true => shared_bin(ctx, &data),
                    false => shared_byte_list(ctx, &data),
                };
                let [a, b, c, d] = (data.len() as u32).to_be_bytes();
                shared_bytes_onto(ctx, &[2, a, b, c, d], tail)
            }
            Reply::Error(name) => {
                let name = shared_byte_list(ctx, name);
                shared_bytes_onto(ctx, &[1], name)
            }
        }
    }
}

type Answer = Result<Reply, &'static [u8]>;

fn int32(bytes: &[u8]) -> Result<i64, &'static [u8]> {
    let bytes = bytes.get(..4).and_then(|b| b.try_into().ok());
    Ok(i32::from_be_bytes(bytes.ok_or(&b"einval"[..])?) as i64)
}

fn offset(at: i64) -> Result<usize, &'static [u8]> {
    usize::try_from(at).map_err(|_| &b"einval"[..])
}

impl RamFile {
    /// None if BEAM has no such command. It then sends no reply.
    pub(crate) fn command(&mut self, command: &[u8]) -> Option<Reply> {
        let (&code, args) = command.split_first()?;
        let answer = match code {
            1 => self.open(args),
            2 => int32(args).and_then(|len| self.read_next(len)),
            3 => self.seek(args),
            4 => self.write_next(args),
            9 | 19 | 38 | 39 => self.need(0).map(|_| Reply::Ok),
            14 => self.truncate(),
            17 => self.pread(args),
            18 => self.pwrite(args),
            30 => Ok(Reply::Data(self.data.clone())),
            37 => Ok(Reply::Number(self.data.len() as u32)),
            _ => return None,
        };
        Some(answer.unwrap_or_else(Reply::Error))
    }

    fn need(&self, mode: u32) -> Result<(), &'static [u8]> {
        if self.mode == 0 || self.mode & mode != mode {
            return Err(b"ebadf");
        }
        Ok(())
    }

    fn open(&mut self, args: &[u8]) -> Answer {
        self.mode = int32(args)? as u32;
        self.position = 0;
        self.data = args[4..].to_vec();
        Ok(Reply::Number(0))
    }

    fn read_at(&self, at: usize, len: i64) -> Result<Vec<u8>, &'static [u8]> {
        self.need(READ)?;
        let rest = self.data.get(at..).unwrap_or_default();
        Ok(rest[..rest.len().min(offset(len)?)].to_vec())
    }

    fn read_next(&mut self, len: i64) -> Answer {
        let data = self.read_at(self.position, len)?;
        self.position += data.len();
        Ok(Reply::Data(data))
    }

    fn pread(&self, args: &[u8]) -> Answer {
        let at = offset(int32(args)?)?;
        let len = int32(&args[4..])?;
        self.read_at(at, len).map(Reply::Data)
    }

    fn write_at(&mut self, at: usize, bytes: &[u8]) -> Answer {
        self.need(WRITE)?;
        let end = at + bytes.len();
        if end as i64 > MAX_SIZE {
            return Err(b"efbig");
        }
        if self.data.len() < end {
            self.data.resize(end, 0);
        }
        self.data[at..end].copy_from_slice(bytes);
        Ok(Reply::Number(bytes.len() as u32))
    }

    fn write_next(&mut self, bytes: &[u8]) -> Answer {
        let reply = self.write_at(self.position, bytes)?;
        self.position += bytes.len();
        Ok(reply)
    }

    fn pwrite(&mut self, args: &[u8]) -> Answer {
        let at = offset(int32(args)?)?;
        self.write_at(at, &args[4..])
    }

    fn seek(&mut self, args: &[u8]) -> Answer {
        self.need(0)?;
        let by = int32(args)?;
        let from = match int32(&args[4..])? {
            0 => 0,
            1 => self.position,
            2 => self.data.len(),
            _ => return Err(b"einval"),
        };
        self.position = offset(from as i64 + by)?;
        Ok(Reply::Number(self.position as u32))
    }

    fn truncate(&mut self) -> Answer {
        self.need(WRITE).map_err(|_| &b"eacces"[..])?;
        // A position after the end extends the file.
        self.data.resize(self.position, 0);
        Ok(Reply::Ok)
    }
}
