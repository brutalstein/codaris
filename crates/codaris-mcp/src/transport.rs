//! Bounded JSON-RPC stdio framing transport.
//! Limits memory *while reading*, so oversized lines cannot exhaust RAM.

use serde_json::{json, Value};
use std::io::{self, BufRead, Read, Write};
use std::panic::{catch_unwind, AssertUnwindSafe};

pub(crate) const MAX_REQUEST_BYTES: usize = 1024 * 1024;

pub(crate) enum Frame {
    Message(Vec<u8>),
    Oversized,
}

pub(crate) fn error(id: Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}

pub(crate) fn success(id: Value, value: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"result":value})
}

/// A transport frame as a JSON-RPC message, or the answer to one that is none.
/// Blank keep-alive lines are neither.
pub(crate) fn parse(frame: Frame) -> Option<Result<Value, Value>> {
    let Frame::Message(buffer) = frame else {
        return Some(Err(error(
            Value::Null,
            -32600,
            "MCP request exceeded 1 MiB",
        )));
    };
    if buffer.iter().all(u8::is_ascii_whitespace) {
        return None;
    }
    Some(serde_json::from_slice(&buffer).map_err(|_| error(Value::Null, -32700, "invalid JSON")))
}

/// One question that fails badly must not take the tools away for the whole session.
pub(crate) fn guarded(
    request: &Value,
    handler: impl FnOnce(&Value) -> Option<Value>,
) -> Option<Value> {
    catch_unwind(AssertUnwindSafe(|| handler(request))).unwrap_or_else(|_| {
        let id = request.get("id")?.clone();
        Some(error(
            id,
            -32603,
            "internal error; use the built-in file tools",
        ))
    })
}

/// Transport loop over any byte stream. Malformed or oversized messages get a
/// JSON-RPC error and the session continues; only I/O failure or EOF ends it.
#[cfg(test)]
pub(crate) fn serve_io(
    mut input: impl BufRead,
    output: &mut impl Write,
    mut handler: impl FnMut(&Value) -> Option<Value>,
) -> io::Result<()> {
    while let Some(frame) = read_frame(&mut input)? {
        let response = match parse(frame) {
            None => continue,
            Some(Err(refusal)) => Some(refusal),
            Some(Ok(request)) => guarded(&request, &mut handler),
        };
        if let Some(response) = response {
            send(output, &response)?;
        }
    }
    Ok(())
}

/// Limit memory *during* read, not after newline-terminated input is buffered.
/// An oversized line is discarded through the reader's own buffer, so a hostile
/// client cannot force allocation beyond `MAX_REQUEST_BYTES`.
pub(crate) fn read_frame(input: &mut impl BufRead) -> io::Result<Option<Frame>> {
    let mut buffer = Vec::new();
    let count = input
        .take((MAX_REQUEST_BYTES + 1) as u64)
        .read_until(b'\n', &mut buffer)?;
    if count == 0 {
        return Ok(None);
    }
    if buffer.len() <= MAX_REQUEST_BYTES {
        return Ok(Some(Frame::Message(buffer)));
    }
    drop(buffer);
    loop {
        let available = input.fill_buf()?;
        if available.is_empty() {
            break;
        }
        if let Some(end) = available.iter().position(|byte| *byte == b'\n') {
            input.consume(end + 1);
            break;
        }
        let length = available.len();
        input.consume(length);
    }
    Ok(Some(Frame::Oversized))
}

pub(crate) fn send(output: &mut impl Write, value: &Value) -> io::Result<()> {
    serde_json::to_writer(&mut *output, value)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    output.write_all(b"\n")?;
    output.flush()
}
