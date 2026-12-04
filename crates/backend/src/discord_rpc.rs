use std::{
    io::{Read, Write},
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};

use serde_json::{Value, json};

const MINECRAFT_APP_ID: u64 = 1402418491272986635;

#[cfg(windows)]
mod pipe {
    use std::{
        fs::OpenOptions,
        io::{self, Read, Write},
    };

    pub struct DiscordPipe(std::fs::File);

    impl DiscordPipe {
        pub fn connect() -> Option<Self> {
            for i in 0..10u32 {
                let path = format!(r"\\.\pipe\discord-ipc-{}", i);
                if let Ok(f) = OpenOptions::new().read(true).write(true).open(&path) {
                    return Some(Self(f));
                }
            }
            None
        }
    }

    impl Read for DiscordPipe {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.0.read(buf)
        }
    }

    impl Write for DiscordPipe {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0.write(buf)
        }

        fn flush(&mut self) -> io::Result<()> {
            self.0.flush()
        }
    }
}

#[cfg(unix)]
mod pipe {
    use std::{
        env,
        io::{self, Read, Write},
        os::unix::net::UnixStream,
    };

    pub struct DiscordPipe(UnixStream);

    impl DiscordPipe {
        pub fn connect() -> Option<Self> {
            let runtime = env::var("XDG_RUNTIME_DIR")
                .or_else(|_| env::var("TMPDIR"))
                .or_else(|_| env::var("TMP"))
                .or_else(|_| env::var("TEMP"))
                .unwrap_or_else(|_| "/tmp".to_string());

            for i in 0..10u32 {
                let path = format!("{}/discord-ipc-{}", runtime, i);
                if let Ok(s) = UnixStream::connect(&path) {
                    return Some(Self(s));
                }
            }
            None
        }
    }

    impl Read for DiscordPipe {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.0.read(buf)
        }
    }

    impl Write for DiscordPipe {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0.write(buf)
        }

        fn flush(&mut self) -> io::Result<()> {
            self.0.flush()
        }
    }
}

#[cfg(not(any(windows, unix)))]
mod pipe {
    use std::io::{self, Read, Write};

    pub struct DiscordPipe;

    impl DiscordPipe {
        pub fn connect() -> Option<Self> {
            None
        }
    }

    impl Read for DiscordPipe {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::new(io::ErrorKind::Unsupported, "not supported"))
        }
    }

    impl Write for DiscordPipe {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::Error::new(io::ErrorKind::Unsupported, "not supported"))
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
}

use pipe::DiscordPipe;

fn write_packet(pipe: &mut DiscordPipe, op: u32, payload: &str) -> std::io::Result<()> {
    let bytes = payload.as_bytes();
    let len = bytes.len() as u32;
    let mut header = [0u8; 8];
    header[..4].copy_from_slice(&op.to_le_bytes());
    header[4..].copy_from_slice(&len.to_le_bytes());
    pipe.write_all(&header)?;
    pipe.write_all(bytes)?;
    pipe.flush()
}

fn read_packet(pipe: &mut DiscordPipe) -> std::io::Result<(u32, Value)> {
    let mut header = [0u8; 8];
    pipe.read_exact(&mut header)?;
    let op = u32::from_le_bytes(header[..4].try_into().unwrap());
    let len = u32::from_le_bytes(header[4..].try_into().unwrap()) as usize;
    let mut body = vec![0u8; len];
    pipe.read_exact(&mut body)?;
    let val: Value = serde_json::from_slice(&body)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    Ok((op, val))
}

struct RpcState {
    pipe: Option<DiscordPipe>,
    pid: u32,
}

pub struct DiscordRpc {
    inner: Arc<Mutex<RpcState>>,
}

impl DiscordRpc {
    pub fn connect() -> Option<Self> {
        let mut pipe = DiscordPipe::connect()?;

        let handshake = json!({ "v": 1, "client_id": MINECRAFT_APP_ID.to_string() }).to_string();
        write_packet(&mut pipe, 0, &handshake).ok()?;

        let (op, _body) = read_packet(&mut pipe).ok()?;
        if op != 1 {
            return None;
        }

        log::info!("Discord RPC connected");

        Some(Self {
            inner: Arc::new(Mutex::new(RpcState {
                pipe: Some(pipe),
                pid: std::process::id(),
            })),
        })
    }

    pub fn set_activity(&self, game_pid: u32) {
        let start_ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);

        let pid = if game_pid > 0 { game_pid } else { std::process::id() };

        let payload = json!({
            "cmd": "SET_ACTIVITY",
            "args": {
                "pid": pid,
                "activity": {
                    "timestamps": {
                        "start": start_ts
                    },
                    "type": 0
                }
            },
            "nonce": uuid_nonce()
        })
        .to_string();

        let mut guard = self.inner.lock().unwrap();
        guard.pid = pid;
        if let Some(pipe) = guard.pipe.as_mut() {
            if let Err(e) = write_packet(pipe, 1, &payload) {
                log::warn!("Failed to set Discord RPC activity: {:?}", e);
                guard.pipe = None;
            } else {
                let _ = read_packet(pipe);
            }
        }
    }

    fn close_inner(pipe: &mut DiscordPipe, pid: u32) {
        let clear = json!({
            "cmd": "SET_ACTIVITY",
            "args": { "pid": pid, "activity": null },
            "nonce": uuid_nonce()
        })
        .to_string();
        let _ = write_packet(pipe, 1, &clear);
        let _ = write_packet(pipe, 2, "{}");
    }
}

impl Drop for DiscordRpc {
    fn drop(&mut self) {
        let mut guard = self.inner.lock().unwrap();
        let pid = guard.pid;
        if let Some(ref mut pipe) = guard.pipe {
            Self::close_inner(pipe, pid);
        }
        guard.pipe = None;
        log::info!("Discord RPC connection closed");
    }
}

fn uuid_nonce() -> String {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("pandora-{}", ts)
}

#[derive(Default)]
pub struct DiscordRpcManager {
    connection: Mutex<Option<DiscordRpc>>,
}

impl DiscordRpcManager {
    pub fn on_game_started(&self, game_pid: u32) {
        let mut guard = self.connection.lock().unwrap();
        if guard.is_none() {
            *guard = DiscordRpc::connect();
        }
        if let Some(rpc) = guard.as_ref() {
            rpc.set_activity(game_pid);
        }
    }

    pub fn on_all_games_stopped(&self) {
        let mut guard = self.connection.lock().unwrap();
        *guard = None;
    }
}
