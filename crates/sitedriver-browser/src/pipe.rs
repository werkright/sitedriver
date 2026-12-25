//! Chrome driven over two pipes instead of a DevTools port, which any program on the machine could connect to and
//! read the signed in profile through. chromey only speaks WebSocket, so a relay in this process hands the pipe to the
//! one client that knows the relay's random address and stops listening as soon as that client is there.
//! Chrome quits by itself when the pipe closes, so it never outlives us.

use anyhow::{Context, Result, bail};
use futures::{SinkExt, StreamExt};
use std::io::{BufRead, BufReader, PipeReader, PipeWriter, Write};
use std::path::Path;
use std::process::{Child, ChildStderr, Command, Stdio};
use std::thread::JoinHandle;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::http::StatusCode;
use tokio_tungstenite::tungstenite::{Message, protocol::WebSocketConfig};

const START: Duration = Duration::from_secs(30);

/// Starts Chrome and gives the address chromey connects to, good for one connection.
pub async fn launch(chrome: &Path, args: &[String], display: &str) -> Result<(Child, String)> {
    let mut command = Command::new(chrome);
    command.arg("--remote-debugging-pipe").args(args).env("DISPLAY", display).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
    let (mut child, from_chrome, to_chrome) = spawn(command).context("start Chrome")?;
    let complaint = child.stderr.take().map(last_line);
    let mut said = reading(from_chrome);
    let told = writing(to_chrome);
    // Chrome hands over to a window that already uses the profile and quits, that shows here and not as a dead socket.
    told.send(br#"{"id":0,"method":"Browser.getVersion"}"#.to_vec()).ok();
    match tokio::time::timeout(START, said.recv()).await {
        Ok(Some(_)) => {}
        Ok(None) => {
            let _ = child.wait();
            let why = complaint.and_then(|c| c.join().ok()).filter(|w| !w.is_empty());
            bail!("Chrome quit right after its start, {}", why.as_deref().unwrap_or("maybe a window with the same profile is still open"))
        }
        Err(_) => bail!("Chrome did not answer within {} seconds", START.as_secs()),
    }
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let mut secret = [0u8; 16];
    getrandom::fill(&mut secret).context("random numbers")?;
    let path = format!("/{:032x}", u128::from_ne_bytes(secret));
    let url = format!("ws://{}{path}", listener.local_addr()?);
    tokio::spawn(relay(listener, path, said, told));
    Ok((child, url))
}

async fn relay(listener: TcpListener, path: String, mut said: UnboundedReceiver<Vec<u8>>, told: UnboundedSender<Vec<u8>>) {
    let config = WebSocketConfig::default().max_message_size(None).max_frame_size(None);
    let socket = loop {
        let Ok((stream, _)) = listener.accept().await else {
            return;
        };
        let _ = stream.set_nodelay(true);
        #[allow(clippy::result_large_err)]
        let known = |request: &Request, response: Response| -> Result<Response, ErrorResponse> {
            if request.uri().path() == path {
                return Ok(response);
            }
            let mut refused = ErrorResponse::new(None);
            *refused.status_mut() = StatusCode::NOT_FOUND;
            Err(refused)
        };
        // A stranger that connects and says nothing must not keep the real client out.
        if let Ok(Ok(socket)) = tokio::time::timeout(Duration::from_secs(2), tokio_tungstenite::accept_hdr_async_with_config(stream, known, Some(config))).await
        {
            break socket;
        }
    };
    drop(listener);
    let (mut out, mut incoming) = socket.split();
    loop {
        tokio::select! {
            message = said.recv() => {
                let Some(text) = message.and_then(|m| String::from_utf8(m).ok()) else { break };
                if out.send(Message::text(text)).await.is_err() {
                    break;
                }
            }
            message = incoming.next() => match message {
                Some(Ok(Message::Text(text))) => {
                    if told.send(text.as_bytes().to_vec()).is_err() {
                        break;
                    }
                }
                Some(Ok(Message::Close(_)) | Err(_)) | None => break,
                Some(Ok(_)) => {}
            }
        }
    }
    let _ = out.close().await;
}

/// Reads what Chrome complains about for as long as it runs, a full pipe would stall it, and keeps the last line.
fn last_line(stderr: ChildStderr) -> JoinHandle<String> {
    std::thread::spawn(move || {
        let mut last = String::new();
        for line in BufReader::new(stderr).split(b'\n').map_while(Result::ok) {
            if !line.trim_ascii().is_empty() {
                last = String::from_utf8_lossy(line.trim_ascii()).into_owned();
            }
        }
        last
    })
}

/// Messages end with a zero byte in both directions.
fn reading(pipe: PipeReader) -> UnboundedReceiver<Vec<u8>> {
    let (tx, rx) = unbounded_channel();
    std::thread::spawn(move || {
        let mut pipe = BufReader::with_capacity(1 << 16, pipe);
        loop {
            let mut message = Vec::new();
            if !matches!(pipe.read_until(0, &mut message), Ok(1..)) || message.pop() != Some(0) || tx.send(message).is_err() {
                return;
            }
        }
    });
    rx
}

fn writing(mut pipe: PipeWriter) -> UnboundedSender<Vec<u8>> {
    let (tx, mut rx) = unbounded_channel::<Vec<u8>>();
    std::thread::spawn(move || {
        while let Some(mut message) = rx.blocking_recv() {
            message.push(0);
            if pipe.write_all(&message).is_err() {
                return;
            }
        }
    });
    tx
}

/// Chrome reads from descriptor 3 and writes to 4.
#[cfg(unix)]
fn spawn(mut command: Command) -> std::io::Result<(Child, PipeReader, PipeWriter)> {
    use std::os::fd::AsRawFd;
    use std::os::unix::process::CommandExt;
    let (chrome_reads, to_chrome) = std::io::pipe()?;
    let (from_chrome, chrome_writes) = std::io::pipe()?;
    let (reads, writes) = (chrome_reads.as_raw_fd(), chrome_writes.as_raw_fd());
    let ok = |code: libc::c_int| {
        if code < 0 { Err(std::io::Error::last_os_error()) } else { Ok(code) }
    };
    // SAFETY: only fcntl and dup2 run between fork and exec, both are async signal safe.
    unsafe {
        command.pre_exec(move || {
            // Copied out of the way first, either end may itself sit on 3 or 4.
            let reads = ok(libc::fcntl(reads, libc::F_DUPFD_CLOEXEC, 10))?;
            let writes = ok(libc::fcntl(writes, libc::F_DUPFD_CLOEXEC, 10))?;
            ok(libc::dup2(reads, 3))?;
            ok(libc::dup2(writes, 4))?;
            Ok(())
        });
    }
    Ok((command.spawn()?, from_chrome, to_chrome))
}

/// Chrome is told the numbers of two handles it inherits.
#[cfg(windows)]
fn spawn(mut command: Command) -> std::io::Result<(Child, PipeReader, PipeWriter)> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation};
    let (chrome_reads, to_chrome) = std::io::pipe()?;
    let (from_chrome, chrome_writes) = std::io::pipe()?;
    let handles = [chrome_reads.as_raw_handle(), chrome_writes.as_raw_handle()];
    for handle in handles {
        // SAFETY: the handle is open, its owner lives until the end of this function.
        if unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
    }
    command.arg(format!("--remote-debugging-io-pipes={},{}", handles[0] as usize, handles[1] as usize));
    Ok((command.spawn()?, from_chrome, to_chrome))
}
