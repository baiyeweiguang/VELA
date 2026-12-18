//! One private, full-duplex channel for this compilation. Only the fixed
//! worker program is passed on the command line, never a project or image.
use super::{codec, error, Json, Result, Vm};
#[cfg(windows)]
use std::net::TcpStream as Channel;
#[cfg(unix)]
use std::os::unix::net::UnixStream as Channel;
use std::{
    io::{self, Read, Write},
    path::Path,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

const POLL: Duration = Duration::from_millis(50);
const TIMEOUT: Duration = Duration::from_secs(30);

struct Process(Child);
impl Drop for Process {
    fn drop(&mut self) {
        // Completed module calls may still own timers or exit hooks.
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
pub(super) struct Worker {
    process: Process,
    socket: Channel,
}

#[cfg(unix)]
fn launch(mut command: Command) -> io::Result<(Process, Channel)> {
    use std::os::fd::OwnedFd;
    let (socket, peer) = Channel::pair()?;
    // Reuse the normally unused stdin descriptor for the peer. No other
    // descriptor needs to be made inheritable across concurrent compiles.
    let child = command
        .arg("0")
        .stdin(Stdio::from(OwnedFd::from(peer)))
        .spawn()?;
    Ok((Process(child), socket))
}

#[cfg(windows)]
fn launch(mut command: Command) -> io::Result<(Process, Channel)> {
    use std::{net::TcpListener, thread::sleep};
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let mut secret = [0; 32];
    getrandom::fill(&mut secret)
        .map_err(|_| io::Error::other("Cannot create Node.js worker token"))?;
    let token = secret
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    let mut process = Process(
        command
            .arg(listener.local_addr()?.port().to_string())
            .stdin(Stdio::piped())
            .spawn()?,
    );
    process
        .0
        .stdin
        .take()
        .ok_or_else(|| io::Error::other("Missing worker pipe"))?
        .write_all(token.as_bytes())?;
    let deadline = Instant::now() + TIMEOUT;
    let mut socket = loop {
        match listener.accept() {
            Ok((channel, _)) => break channel,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                if process.0.try_wait()?.is_some() {
                    return Err(io::Error::other("Worker exited"));
                }
                if Instant::now() > deadline {
                    return Err(io::Error::other("Worker handshake timed out"));
                }
                sleep(POLL)
            }
            Err(e) => return Err(e),
        }
    };
    // Winsock inherits the listener's nonblocking mode. Wait for the
    // handshake bytes even when accept wins the race with the first write.
    socket.set_nonblocking(false)?;
    socket.set_nodelay(true)?;
    socket.set_read_timeout(Some(TIMEOUT))?;
    let mut got = [0; 64];
    socket.read_exact(&mut got)?;
    if got != token.as_bytes() {
        return Err(io::Error::other("Invalid Node.js worker handshake"));
    }
    Ok((process, socket))
}

impl Worker {
    pub(super) fn start(path: &Path) -> io::Result<Self> {
        let mut command = Command::new(path);
        command
            .env_remove("NODE_OPTIONS")
            .env_remove("NODE_PATH")
            .args(["--input-type=module", "--eval", include_str!("worker.mjs")])
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let (process, socket) = launch(command)?;
        socket.set_write_timeout(Some(POLL))?;
        socket.set_read_timeout(Some(POLL))?;
        Ok(Self { process, socket })
    }
    fn poll(
        &mut self,
        vm: &mut Vm,
        at: usize,
        deadline: Instant,
        mut operation: impl FnMut(&mut Channel) -> io::Result<usize>,
    ) -> Result<usize> {
        while Instant::now() < deadline {
            vm.charge(at, 0, 0)?;
            match operation(&mut self.socket) {
                Ok(0) => return Err(error(at, "Node.js worker closed the connection")),
                Ok(n) => return Ok(n),
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::TimedOut
                            | io::ErrorKind::WouldBlock
                            | io::ErrorKind::Interrupted
                    ) =>
                {
                    if self.process.0.try_wait().is_ok_and(|r| r.is_some()) {
                        return Err(error(at, "Node.js worker exited"));
                    }
                }
                Err(e) => return Err(error(at, e.to_string())),
            }
        }
        Err(error(at, "Node.js timed out after 30 seconds"))
    }
    fn read(&mut self, vm: &mut Vm, at: usize, deadline: Instant, n: usize) -> Result<Vec<u8>> {
        let mut data = vec![0; n];
        let mut start = 0;
        while start < n {
            start += self.poll(vm, at, deadline, |stream| stream.read(&mut data[start..]))?;
        }
        Ok(data)
    }
    pub(super) fn exchange(
        &mut self,
        vm: &mut Vm,
        at: usize,
        data: &[u8],
        binary: &[u8],
    ) -> Result<(Json, Vec<u8>)> {
        let deadline = Instant::now() + TIMEOUT;
        let mut header = [0u8; 8];
        header[..4].copy_from_slice(&(data.len() as u32).to_be_bytes());
        header[4..].copy_from_slice(&(binary.len() as u32).to_be_bytes());
        for mut part in [header.as_slice(), data, binary] {
            while !part.is_empty() {
                let n = self.poll(vm, at, deadline, |stream| stream.write(part))?;
                part = &part[n..];
            }
        }
        let header = self.read(vm, at, deadline, 8)?;
        let size = u32::from_be_bytes(header[..4].try_into().unwrap()) as usize;
        let raw = u32::from_be_bytes(header[4..].try_into().unwrap()) as usize;
        codec::check(vm, at, size, raw)?;
        vm.charge(at, 1 + (size + raw) / 64, size + raw)?;
        let data = self.read(vm, at, deadline, size)?;
        let mut response = codec::reply(at, &data)?;
        match response["ok"].as_bool() {
            Some(true) if response.get("value").is_some() => {
                Ok((response["value"].take(), self.read(vm, at, deadline, raw)?))
            }
            Some(false) => {
                let mut e = error(
                    at,
                    response["error"]
                        .as_str()
                        .unwrap_or("worker error")
                        .chars()
                        .take(512)
                        .collect::<String>(),
                );
                if let Some(stack) = response["stack"].as_str() {
                    e.details.insert(
                        "javascript_stack".into(),
                        stack.chars().take(4096).collect::<String>().into(),
                    );
                }
                Err(e)
            }
            _ => Err(error(at, "Invalid Node.js worker response")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocked_read_reports_the_call_site_on_timeout() {
        // An idle worker waits for the next request, so the response read stalls.
        let node = Path::new("node");
        if !Command::new(node)
            .args([
                "-e",
                "process.exit(require('node:module').registerHooks ? 0 : 1)",
            ])
            .status()
            .is_ok_and(|status| status.success())
        {
            return;
        }
        let mut worker = Worker::start(node).unwrap();
        let mut vm = Vm::new(Default::default());
        let err = worker
            .read(&mut vm, 48, Instant::now() + POLL, 8)
            .unwrap_err();
        assert_eq!(err.at, 48);
        assert_eq!(err.code, "E_NODE");
        assert!(err.message.contains("timed out"));
    }
}
