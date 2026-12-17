//! PID 1 of the sitedriver-chrome image. Starts Xvfb (headless Chrome fails bot checks), keeps Google Chrome running
//! on it, makes Chrome's DevTools port (localhost only) reachable from the container network, reaps the orphans a
//! crashed Chrome leaves behind and closes Chrome cleanly on `docker stop` so the profile is not left half written.

use nix::sys::signal::{Signal, kill};
use nix::sys::wait::{WaitStatus, waitpid};
use nix::unistd::Pid;
use std::net::{TcpListener, TcpStream};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::time::Duration;

const SCREEN: &str = "1366x900x24";
const DEVTOOLS: u16 = 9222;
const EXPOSED: u16 = 9223;

static STOPPING: AtomicBool = AtomicBool::new(false);
static CHROME: AtomicI32 = AtomicI32::new(0);
static XVFB: AtomicI32 = AtomicI32::new(0);

fn main() {
    let _ = std::fs::remove_file("/tmp/.X99-lock");
    let xvfb = Command::new("Xvfb").args([":99", "-screen", "0", SCREEN, "-nolisten", "tcp"]).spawn().expect("start Xvfb").id();
    XVFB.store(xvfb as i32, Ordering::SeqCst);
    std::thread::spawn(forward);
    std::thread::spawn(stop_on_signal);
    CHROME.store(chrome(), Ordering::SeqCst);
    loop {
        match waitpid(None, None) {
            Ok(WaitStatus::Exited(pid, _) | WaitStatus::Signaled(pid, _, _)) => {
                let stopping = STOPPING.load(Ordering::SeqCst);
                if pid.as_raw() == XVFB.load(Ordering::SeqCst) && !stopping {
                    eprintln!("Xvfb exited, stopping so the container restarts");
                    let _ = kill(Pid::from_raw(CHROME.load(Ordering::SeqCst)), Signal::SIGTERM);
                    std::process::exit(1);
                }
                if pid.as_raw() == CHROME.load(Ordering::SeqCst) {
                    if stopping {
                        std::process::exit(0);
                    }
                    eprintln!("Chrome exited, starting it again");
                    std::thread::sleep(Duration::from_secs(2));
                    CHROME.store(chrome(), Ordering::SeqCst);
                }
            }
            Ok(_) => {}
            Err(nix::errno::Errno::ECHILD) => std::process::exit(0),
            Err(_) => {}
        }
    }
}

fn chrome() -> i32 {
    for lock in ["SingletonLock", "SingletonSocket", "SingletonCookie"] {
        let _ = std::fs::remove_file(format!("/profile/{lock}"));
    }
    let extra = std::env::var("CHROME_ARGS").unwrap_or_default();
    Command::new("google-chrome-stable")
        .args([
            "--user-data-dir=/profile",
            &format!("--remote-debugging-port={DEVTOOLS}"),
            "--no-first-run",
            "--no-default-browser-check",
            "--password-store=basic",
            "--disable-blink-features=AutomationControlled",
            "--disable-dev-shm-usage",
            "--disable-breakpad",
            "--disable-background-timer-throttling",
            "--disable-backgrounding-occluded-windows",
            "--disable-renderer-backgrounding",
            "--no-sandbox",
            "--lang=de-DE",
            "--window-size=1366,900",
        ])
        .args(extra.split_whitespace())
        .arg("about:blank")
        .spawn()
        .expect("start Chrome")
        .id() as i32
}

/// Chrome closes its profile cleanly on SIGTERM, Xvfb goes after it.
fn stop_on_signal() {
    let mut signals = signal_hook::iterator::Signals::new([signal_hook::consts::SIGTERM, signal_hook::consts::SIGINT]).expect("signal handler");
    if signals.forever().next().is_some() {
        STOPPING.store(true, Ordering::SeqCst);
        let _ = kill(Pid::from_raw(CHROME.load(Ordering::SeqCst)), Signal::SIGTERM);
        std::thread::sleep(Duration::from_secs(8));
        let _ = kill(Pid::from_raw(XVFB.load(Ordering::SeqCst)), Signal::SIGTERM);
        std::process::exit(0);
    }
}

/// Chrome binds DevTools to localhost only, every connection to the exposed port is piped through to it.
fn forward() {
    let listener = TcpListener::bind(("0.0.0.0", EXPOSED)).expect("listen for DevTools");
    for client in listener.incoming().flatten() {
        std::thread::spawn(move || {
            let Ok(chrome) = TcpStream::connect(("127.0.0.1", DEVTOOLS)) else { return };
            let (Ok(mut client_read), Ok(mut chrome_write)) = (client.try_clone(), chrome.try_clone()) else { return };
            let upstream = std::thread::spawn(move || {
                let _ = std::io::copy(&mut client_read, &mut chrome_write);
                let _ = chrome_write.shutdown(std::net::Shutdown::Write);
            });
            let (mut chrome_read, mut client_write) = (chrome, client);
            let _ = std::io::copy(&mut chrome_read, &mut client_write);
            let _ = client_write.shutdown(std::net::Shutdown::Write);
            let _ = upstream.join();
        });
    }
}
