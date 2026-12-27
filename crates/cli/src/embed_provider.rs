//! L5 local [`EmbeddingProvider`] implementations for `ga-library-cli` keeping
//! `ga-library-core` strictly L0-L1 GPU-free and zero-network.
//!
//! Provides two zero-new-crate providers:
//! - [`LocalHttpEmbeddingProvider`]: loopback HTTP/1.1 client supporting Ollama (`/api/embed`)
//!   and OpenAI-compatible (`/v1/embeddings`) local embedding servers (fails closed on
//!   non-loopback hosts unless `allow_remote` is explicitly opted in).
//! - [`CommandEmbeddingProvider`]: local executable/script adapter reading JSON
//!   `{"model": "...", "texts": [...]}` on stdin and writing `{"vectors": [[...]]}` on stdout.

use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::process::{Command, Stdio};
use std::time::Duration;

use ga_library_core::{EmbeddingProvenance, EmbeddingProvider, LibraryError, VectorMetric};
use serde_json::{Value, json};

/// Maximum HTTP response payload accepted from a local embedding server (`32 MiB`).
const MAX_EMBED_HTTP_BYTES: usize = 32 * 1024 * 1024;

/// Parsed HTTP endpoint for [`LocalHttpEmbeddingProvider`].
#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedHttpEndpoint {
    host: String,
    port: u16,
    path: String,
    host_header: String,
}

/// Loopback HTTP/1.1 embedding provider supporting Ollama (`/api/embed`) and
/// OpenAI-compatible (`/v1/embeddings`) local inference daemons.
#[derive(Debug, Clone)]
pub(crate) struct LocalHttpEmbeddingProvider {
    endpoint: ParsedHttpEndpoint,
    provenance: EmbeddingProvenance,
    timeout: Duration,
}

impl LocalHttpEmbeddingProvider {
    /// Construct and probe a local HTTP embedding provider to verify exact vector dimensionality.
    pub(crate) fn connect(
        url: &str,
        model: &str,
        metric: VectorMetric,
        model_sha256: Option<String>,
        allow_remote: bool,
    ) -> Result<Self, LibraryError> {
        let model = model.trim();
        if model.is_empty() {
            return Err(LibraryError::InvalidInput {
                context: "LocalHttpEmbeddingProvider::connect".to_string(),
                reason: "embedding model name must not be empty".to_string(),
            });
        }
        let endpoint = parse_http_endpoint(url, allow_remote)?;
        let timeout = Duration::from_secs(30);
        let probe = post_embeddings_http(&endpoint, model, &["ga-library-probe"], timeout)?;
        let dims = probe
            .first()
            .map(Vec::len)
            .filter(|&d| d > 0)
            .ok_or_else(|| LibraryError::Format {
                context: "LocalHttpEmbeddingProvider::connect".to_string(),
                reason: "embedding server returned empty probe vector".to_string(),
            })?;
        Ok(Self {
            endpoint,
            provenance: EmbeddingProvenance {
                model: model.to_string(),
                model_sha256,
                dims,
                metric,
                normalized: metric == VectorMetric::Cosine,
                quantization: "f32".to_string(),
            },
            timeout,
        })
    }
}

impl EmbeddingProvider for LocalHttpEmbeddingProvider {
    fn provenance(&self) -> EmbeddingProvenance {
        self.provenance.clone()
    }

    fn embed_texts(&self, texts: &[&str]) -> Result<Vec<Vec<f32>>, LibraryError> {
        if texts.is_empty() {
            return Ok(Vec::new());
        }
        let vectors =
            post_embeddings_http(&self.endpoint, &self.provenance.model, texts, self.timeout)?;
        validate_vector_batch(
            &vectors,
            texts.len(),
            self.provenance.dims,
            "LocalHttpEmbeddingProvider",
        )?;
        Ok(vectors)
    }
}

/// Local subprocess [`EmbeddingProvider`] invoking any installed embedder script/binary.
#[derive(Debug, Clone)]
pub(crate) struct CommandEmbeddingProvider {
    program: String,
    args: Vec<String>,
    provenance: EmbeddingProvenance,
}

impl CommandEmbeddingProvider {
    /// Parse a command line (`program [arg ...]`) and probe dimensionality once.
    pub(crate) fn from_command_line(
        command_line: &str,
        model: &str,
        metric: VectorMetric,
        model_sha256: Option<String>,
    ) -> Result<Self, LibraryError> {
        let model = model.trim();
        if model.is_empty() {
            return Err(LibraryError::InvalidInput {
                context: "CommandEmbeddingProvider".to_string(),
                reason: "embedding model name must not be empty".to_string(),
            });
        }
        let parts = split_command_words(command_line)?;
        let (program, args) = parts
            .split_first()
            .ok_or_else(|| LibraryError::InvalidInput {
                context: "CommandEmbeddingProvider".to_string(),
                reason: "embedder command must not be empty".to_string(),
            })?;
        let probe = run_command_embedder(program, args, model, &["ga-library-probe"])?;
        let dims = probe
            .first()
            .map(Vec::len)
            .filter(|&d| d > 0)
            .ok_or_else(|| LibraryError::Format {
                context: "CommandEmbeddingProvider".to_string(),
                reason: "embedder command returned empty probe vector".to_string(),
            })?;
        Ok(Self {
            program: program.clone(),
            args: args.to_vec(),
            provenance: EmbeddingProvenance {
                model: model.to_string(),
                model_sha256,
                dims,
                metric,
                normalized: metric == VectorMetric::Cosine,
                quantization: "f32".to_string(),
            },
        })
    }
}

impl EmbeddingProvider for CommandEmbeddingProvider {
    fn provenance(&self) -> EmbeddingProvenance {
        self.provenance.clone()
    }

    fn embed_texts(&self, texts: &[&str]) -> Result<Vec<Vec<f32>>, LibraryError> {
        if texts.is_empty() {
            return Ok(Vec::new());
        }
        let vectors =
            run_command_embedder(&self.program, &self.args, &self.provenance.model, texts)?;
        validate_vector_batch(
            &vectors,
            texts.len(),
            self.provenance.dims,
            "CommandEmbeddingProvider",
        )?;
        Ok(vectors)
    }
}

fn parse_http_endpoint(raw: &str, allow_remote: bool) -> Result<ParsedHttpEndpoint, LibraryError> {
    let trimmed = raw.trim();
    let Some(rest) = trimmed.strip_prefix("http://") else {
        return Err(LibraryError::InvalidInput {
            context: "parse_http_endpoint".to_string(),
            reason: format!(
                "endpoint '{trimmed}' must start with 'http://' (loopback local embedder)"
            ),
        });
    };
    let (authority, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/api/embed"),
    };
    if authority.is_empty() {
        return Err(LibraryError::InvalidInput {
            context: "parse_http_endpoint".to_string(),
            reason: "endpoint host must not be empty".to_string(),
        });
    }
    let (host, port) = if let Some(after_bracket) = authority.strip_prefix('[') {
        let Some((ipv6, tail)) = after_bracket.split_once(']') else {
            return Err(LibraryError::InvalidInput {
                context: "parse_http_endpoint".to_string(),
                reason: format!("malformed IPv6 host in '{trimmed}'"),
            });
        };
        let port = if let Some(port_raw) = tail.strip_prefix(':') {
            port_raw
                .parse::<u16>()
                .map_err(|_| LibraryError::InvalidInput {
                    context: "parse_http_endpoint".to_string(),
                    reason: format!("invalid port '{port_raw}'"),
                })?
        } else {
            80
        };
        (format!("[{ipv6}]"), port)
    } else if let Some((h, port_raw)) = authority.rsplit_once(':') {
        let port = port_raw
            .parse::<u16>()
            .map_err(|_| LibraryError::InvalidInput {
                context: "parse_http_endpoint".to_string(),
                reason: format!("invalid port '{port_raw}'"),
            })?;
        (h.to_string(), port)
    } else {
        (authority.to_string(), 80)
    };

    let is_loopback = matches!(
        host.to_ascii_lowercase().as_str(),
        "127.0.0.1" | "localhost" | "[::1]" | "::1"
    );
    if !allow_remote && !is_loopback {
        return Err(LibraryError::InvalidInput {
            context: "parse_http_endpoint".to_string(),
            reason: format!(
                "refusing non-loopback embedding host '{host}' without explicit --allow-remote"
            ),
        });
    }

    Ok(ParsedHttpEndpoint {
        host: host.clone(),
        port,
        path: path.to_string(),
        host_header: format!("{host}:{port}"),
    })
}

fn post_embeddings_http(
    endpoint: &ParsedHttpEndpoint,
    model: &str,
    texts: &[&str],
    timeout: Duration,
) -> Result<Vec<Vec<f32>>, LibraryError> {
    let payload = serde_json::to_vec(&json!({
        "model": model,
        "input": texts,
    }))
    .map_err(|err| LibraryError::Format {
        context: "post_embeddings_http".to_string(),
        reason: err.to_string(),
    })?;

    let addr = format!("{}:{}", endpoint.host, endpoint.port);
    let mut stream = connect_with_timeout(&addr, timeout)?;
    stream
        .set_read_timeout(Some(timeout))
        .map_err(|err| LibraryError::Storage {
            context: "post_embeddings_http".to_string(),
            reason: format!("set_read_timeout failed: {err}"),
        })?;
    stream
        .set_write_timeout(Some(timeout))
        .map_err(|err| LibraryError::Storage {
            context: "post_embeddings_http".to_string(),
            reason: format!("set_write_timeout failed: {err}"),
        })?;

    let req = format!(
        "POST {} HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        endpoint.path,
        endpoint.host_header,
        payload.len()
    );
    let mut wire = Vec::with_capacity(req.len() + payload.len());
    wire.extend_from_slice(req.as_bytes());
    wire.extend_from_slice(&payload);
    stream
        .write_all(&wire)
        .and_then(|()| stream.flush())
        .map_err(|err| LibraryError::Storage {
            context: "post_embeddings_http".to_string(),
            reason: format!("HTTP write failed: {err}"),
        })?;

    let mut raw = Vec::new();
    let mut limited = stream.take((MAX_EMBED_HTTP_BYTES + 1) as u64);
    limited
        .read_to_end(&mut raw)
        .map_err(|err| LibraryError::Storage {
            context: "post_embeddings_http".to_string(),
            reason: format!("HTTP read failed: {err}"),
        })?;
    if raw.len() > MAX_EMBED_HTTP_BYTES {
        return Err(LibraryError::Format {
            context: "post_embeddings_http".to_string(),
            reason: "embedding HTTP response exceeded 32 MiB cap".to_string(),
        });
    }

    let split_pos = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| LibraryError::Format {
            context: "post_embeddings_http".to_string(),
            reason: "malformed HTTP response (missing header separator)".to_string(),
        })?;
    let head = String::from_utf8_lossy(&raw[..split_pos]);
    let status_code = head
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .unwrap_or(0);
    let body_raw = &raw[split_pos + 4..];
    let body_bytes = if is_chunked_transfer(&head) {
        decode_chunked_body(body_raw)?
    } else {
        body_raw.to_vec()
    };
    if !(200..300).contains(&status_code) {
        let preview = String::from_utf8_lossy(&body_bytes);
        return Err(LibraryError::Storage {
            context: "post_embeddings_http".to_string(),
            reason: format!("embedding server returned HTTP {status_code}: {preview}"),
        });
    }
    let val: Value = serde_json::from_slice(&body_bytes).map_err(|err| LibraryError::Format {
        context: "post_embeddings_http".to_string(),
        reason: format!("invalid JSON from embedding server: {err}"),
    })?;
    extract_vectors_from_json(&val)
}

fn connect_with_timeout(addr: &str, timeout: Duration) -> Result<TcpStream, LibraryError> {
    let addrs: Vec<_> = addr
        .to_socket_addrs()
        .map_err(|err| LibraryError::Storage {
            context: "post_embeddings_http".to_string(),
            reason: format!("cannot resolve {addr}: {err}"),
        })?
        .collect();
    if addrs.is_empty() {
        return Err(LibraryError::Storage {
            context: "post_embeddings_http".to_string(),
            reason: format!("cannot resolve {addr}: no socket addresses returned"),
        });
    }
    let mut last_err = None;
    for sock in addrs {
        match TcpStream::connect_timeout(&sock, timeout) {
            Ok(stream) => return Ok(stream),
            Err(err) => last_err = Some(err),
        }
    }
    let detail = last_err.map_or_else(|| "no reachable address".to_string(), |e| e.to_string());
    Err(LibraryError::Storage {
        context: "post_embeddings_http".to_string(),
        reason: format!("cannot connect to {addr}: {detail}"),
    })
}

fn is_chunked_transfer(head: &str) -> bool {
    head.lines().skip(1).any(|line| {
        let Some((name, value)) = line.split_once(':') else {
            return false;
        };
        name.trim().eq_ignore_ascii_case("transfer-encoding")
            && value
                .split(',')
                .any(|tok| tok.trim().eq_ignore_ascii_case("chunked"))
    })
}

fn decode_chunked_body(raw: &[u8]) -> Result<Vec<u8>, LibraryError> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    let mut saw_terminator = false;
    while pos < raw.len() {
        let Some(crlf) = raw[pos..].windows(2).position(|w| w == b"\r\n") else {
            return Err(LibraryError::Format {
                context: "decode_chunked_body".to_string(),
                reason: "malformed chunked HTTP body (missing CRLF after chunk size)".to_string(),
            });
        };
        let size_str = String::from_utf8_lossy(&raw[pos..pos + crlf]);
        let hex_only = size_str.split(';').next().unwrap_or("").trim();
        let chunk_len =
            usize::from_str_radix(hex_only, 16).map_err(|err| LibraryError::Format {
                context: "decode_chunked_body".to_string(),
                reason: format!("invalid chunk size '{hex_only}': {err}"),
            })?;
        pos += crlf + 2;
        if chunk_len == 0 {
            saw_terminator = true;
            break;
        }
        let end = pos
            .checked_add(chunk_len)
            .ok_or_else(|| LibraryError::Format {
                context: "decode_chunked_body".to_string(),
                reason: "chunk length overflow".to_string(),
            })?;
        if end > raw.len() {
            return Err(LibraryError::Format {
                context: "decode_chunked_body".to_string(),
                reason: "truncated chunked HTTP body".to_string(),
            });
        }
        out.extend_from_slice(&raw[pos..end]);
        pos = end;
        if raw.get(pos..pos + 2) != Some(b"\r\n") {
            return Err(LibraryError::Format {
                context: "decode_chunked_body".to_string(),
                reason: "malformed chunked HTTP body (missing CRLF after chunk data)".to_string(),
            });
        }
        pos += 2;
    }
    if !saw_terminator {
        return Err(LibraryError::Format {
            context: "decode_chunked_body".to_string(),
            reason: "chunked HTTP body missing terminating 0-length chunk".to_string(),
        });
    }
    Ok(out)
}

fn run_command_embedder(
    program: &str,
    args: &[String],
    model: &str,
    texts: &[&str],
) -> Result<Vec<Vec<f32>>, LibraryError> {
    let payload = serde_json::to_vec(&json!({
        "model": model,
        "texts": texts,
    }))
    .map_err(|err| LibraryError::Format {
        context: "CommandEmbeddingProvider".to_string(),
        reason: err.to_string(),
    })?;

    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| LibraryError::Storage {
            context: "CommandEmbeddingProvider".to_string(),
            reason: format!("cannot spawn '{program}': {err}"),
        })?;
    let writer = child.stdin.take().map(|mut stdin| {
        std::thread::spawn(move || -> std::io::Result<()> {
            stdin.write_all(&payload)?;
            stdin.flush()
        })
    });
    let output = child
        .wait_with_output()
        .map_err(|err| LibraryError::Storage {
            context: "CommandEmbeddingProvider".to_string(),
            reason: format!("waiting on '{program}' failed: {err}"),
        })?;
    let write_res = match writer {
        Some(handle) => match handle.join() {
            Ok(res) => res,
            Err(_) => Err(std::io::Error::other("stdin writer thread panicked")),
        },
        None => Ok(()),
    };
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(LibraryError::Storage {
            context: "CommandEmbeddingProvider".to_string(),
            reason: format!(
                "'{program}' exited with {}: {}",
                output.status,
                stderr.trim()
            ),
        });
    }
    if let Err(err) = write_res {
        return Err(LibraryError::Storage {
            context: "CommandEmbeddingProvider".to_string(),
            reason: format!("stdin write to '{program}' failed: {err}"),
        });
    }
    let val: Value =
        serde_json::from_slice(&output.stdout).map_err(|err| LibraryError::Format {
            context: "CommandEmbeddingProvider".to_string(),
            reason: format!("invalid JSON from '{program}': {err}"),
        })?;
    extract_vectors_from_json(&val)
}

fn extract_vectors_from_json(val: &Value) -> Result<Vec<Vec<f32>>, LibraryError> {
    if let Some(arr) = val
        .get("vectors")
        .or_else(|| val.get("embeddings"))
        .and_then(Value::as_array)
    {
        return arr.iter().map(parse_f32_vec).collect();
    }
    if let Some(data) = val.get("data").and_then(Value::as_array) {
        let mut out = Vec::with_capacity(data.len());
        for row in data {
            let emb = row.get("embedding").ok_or_else(|| LibraryError::Format {
                context: "extract_vectors_from_json".to_string(),
                reason: "OpenAI-style data item missing 'embedding' field".to_string(),
            })?;
            out.push(parse_f32_vec(emb)?);
        }
        return Ok(out);
    }
    Err(LibraryError::Format {
        context: "extract_vectors_from_json".to_string(),
        reason: "expected JSON containing 'vectors', 'embeddings', or 'data[].embedding'"
            .to_string(),
    })
}

fn parse_f32_vec(val: &Value) -> Result<Vec<f32>, LibraryError> {
    let arr = val.as_array().ok_or_else(|| LibraryError::Format {
        context: "parse_f32_vec".to_string(),
        reason: "expected JSON float array for embedding vector".to_string(),
    })?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let n = item.as_f64().ok_or_else(|| LibraryError::Format {
            context: "parse_f32_vec".to_string(),
            reason: "embedding vector element must be a number".to_string(),
        })? as f32;
        if !n.is_finite() {
            return Err(LibraryError::Format {
                context: "parse_f32_vec".to_string(),
                reason: "embedding vector element must be finite".to_string(),
            });
        }
        out.push(n);
    }
    Ok(out)
}

fn validate_vector_batch(
    vectors: &[Vec<f32>],
    expected_count: usize,
    expected_dims: usize,
    ctx: &str,
) -> Result<(), LibraryError> {
    if vectors.len() != expected_count {
        return Err(LibraryError::Format {
            context: ctx.to_string(),
            reason: format!(
                "expected {expected_count} embeddings, provider returned {}",
                vectors.len()
            ),
        });
    }
    for (idx, v) in vectors.iter().enumerate() {
        if v.len() != expected_dims {
            return Err(LibraryError::Format {
                context: ctx.to_string(),
                reason: format!(
                    "embedding[{idx}] has {} dims, expected {expected_dims}",
                    v.len()
                ),
            });
        }
    }
    Ok(())
}

fn split_command_words(raw: &str) -> Result<Vec<String>, LibraryError> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut in_single = false;
    let mut in_double = false;
    for ch in raw.chars() {
        match ch {
            '\'' if !in_double => in_single = !in_single,
            '"' if !in_single => in_double = !in_double,
            c if c.is_whitespace() && !in_single && !in_double => {
                if !current.is_empty() {
                    words.push(std::mem::take(&mut current));
                }
            }
            other => current.push(other),
        }
    }
    if in_single || in_double {
        return Err(LibraryError::InvalidInput {
            context: "split_command_words".to_string(),
            reason: "unterminated quote in embedder command".to_string(),
        });
    }
    if !current.is_empty() {
        words.push(current);
    }
    Ok(words)
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::time::Duration;

    use super::{
        connect_with_timeout, decode_chunked_body, is_chunked_transfer, parse_http_endpoint,
        post_embeddings_http, run_command_embedder,
    };
    use ga_library_core::LibraryError;

    #[test]
    fn chunked_transfer_detection_and_strict_framing_enforce_negative_controls() {
        assert!(is_chunked_transfer(
            "HTTP/1.1 200 OK\r\nTransfer-Encoding:  chunked\r\n"
        ));
        assert!(is_chunked_transfer(
            "HTTP/1.1 200 OK\r\ntransfer-encoding: gzip, chunked\r\n"
        ));
        assert!(!is_chunked_transfer(
            "HTTP/1.1 200 OK\r\nContent-Length: 42\r\n"
        ));

        let decoded = decode_chunked_body(b"5;ext=1\r\nhello\r\n6\r\n world\r\n0\r\n\r\n");
        assert_eq!(decoded.ok().as_deref(), Some(b"hello world".as_slice()));

        for bad in [
            b"5\r\nhello\r\n".as_slice(),
            b"5\r\nhel".as_slice(),
            b"5\r\nhelloXX0\r\n\r\n".as_slice(),
            b"nothex\r\n".as_slice(),
            b"5".as_slice(),
        ] {
            assert!(
                matches!(decode_chunked_body(bad), Err(LibraryError::Format { .. })),
                "expected Format error for {bad:?}"
            );
        }
    }

    #[test]
    fn connect_with_timeout_and_http_chunked_round_trip_and_reject_malformed()
    -> Result<(), Box<dyn std::error::Error>> {
        assert!(matches!(
            connect_with_timeout("127.0.0.1:1", Duration::from_millis(200)),
            Err(LibraryError::Storage { .. })
        ));
        assert!(matches!(
            connect_with_timeout("not a valid host:99999", Duration::from_millis(200)),
            Err(LibraryError::Storage { .. })
        ));

        let listener = TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        let server = std::thread::spawn(move || {
            for idx in 0..2 {
                if let Ok((mut sock, _)) = listener.accept() {
                    let mut buf = [0u8; 1024];
                    let _ = sock.read(&mut buf);
                    let resp = if idx == 0 {
                        "HTTP/1.1 200 OK\r\nTransfer-Encoding:  chunked\r\n\r\n15\r\n{\"vectors\":[[1.0,2.0]\r\n2\r\n]}\r\n0\r\n\r\n"
                    } else {
                        "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n15\r\n{\"vectors\":[[1.0,2.0]\r\n"
                    };
                    let _ = sock.write_all(resp.as_bytes());
                }
            }
        });
        let ep = parse_http_endpoint(&format!("http://127.0.0.1:{port}/embed"), false)?;
        let ok_vecs = post_embeddings_http(&ep, "test-model", &["hi"], Duration::from_secs(2))?;
        assert_eq!(ok_vecs, vec![vec![1.0_f32, 2.0_f32]]);
        assert!(matches!(
            post_embeddings_http(&ep, "test-model", &["hi"], Duration::from_secs(2)),
            Err(LibraryError::Format { .. })
        ));
        let _ = server.join();
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn run_command_embedder_streams_large_stdin_without_deadlock_and_surfaces_errors()
    -> Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir()?;
        let ok_script = tmp.path().join("embed-ok.sh");
        // Write stdout before draining stdin to verify parent does not deadlock on >128 KiB stdin.
        std::fs::write(
            &ok_script,
            "#!/bin/sh\nprintf '{\"vectors\":[[0.5,1.5]]}'\ncat >/dev/null\n",
        )?;
        std::fs::set_permissions(&ok_script, std::fs::Permissions::from_mode(0o755))?;
        let large_text = "x".repeat(200_000);
        let vecs = run_command_embedder(
            &ok_script.display().to_string(),
            &[],
            "mock-model",
            &[large_text.as_str()],
        )?;
        assert_eq!(vecs, vec![vec![0.5_f32, 1.5_f32]]);

        let fail_script = tmp.path().join("embed-fail.sh");
        std::fs::write(&fail_script, "#!/bin/sh\necho 'embed failed' >&2\nexit 3\n")?;
        std::fs::set_permissions(&fail_script, std::fs::Permissions::from_mode(0o755))?;
        assert!(matches!(
            run_command_embedder(
                &fail_script.display().to_string(),
                &[],
                "mock-model",
                &[large_text.as_str()],
            ),
            Err(LibraryError::Storage { .. })
        ));
        Ok(())
    }
}
