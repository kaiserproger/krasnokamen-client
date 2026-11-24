use super::packet_ids::{configuration, login, play};
use super::{MAX_FRAME, Reader, Result, Writer, extract, frame};
use parking_lot::Mutex;
use std::{
    io::{Read, Write},
    net::{Shutdown, TcpStream, ToSocketAddrs},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    thread,
    time::Duration,
};
/// Java's `UUID.nameUUIDFromBytes("OfflinePlayer:" + name)`: the identity an
/// offline-mode server derives from the login name.
pub fn offline_uuid(username: &str) -> [u8; 16] {
    let mut uuid = md5::compute(format!("OfflinePlayer:{username}")).0;
    uuid[6] = (uuid[6] & 15) | 48;
    uuid[8] = (uuid[8] & 63) | 128;
    uuid
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Login,
    Configuration,
    Play,
}
pub enum Event {
    Status(serde_json::Value),
    Packet(Phase, i32, Vec<u8>),
    Error(String),
}
impl Event {
    fn queued_bytes(&self) -> usize {
        // Charge the payload's allocation, the enum, and conservative channel/
        // allocator overhead even for tiny packets. Status JSON is bounded by
        // its 32767-byte input; charge a full frame for its parsed tree.
        let payload = match self {
            Self::Packet(_, _, body) => body.capacity(),
            Self::Status(_) => MAX_FRAME,
            Self::Error(error) => error.capacity(),
        };
        payload + std::mem::size_of::<Self>() + 64
    }
}
const MAX_INBOUND_BACKLOG_BYTES: usize = 64 * 1024 * 1024;
/// Outbound packets the session may queue ahead of the I/O owner. The session
/// emits a few packets per tick and the owner drains continuously, so reaching
/// this means the writer is genuinely stalled (TCP backpressure, the same
/// condition the write timeout reports) rather than a momentary burst.
const MAX_OUTBOUND_BACKLOG: usize = 8192;
struct ConnectionState {
    cancelled: AtomicBool,
    recording_complete: AtomicBool,
    outbound_backlog: AtomicUsize,
    inbound_bytes: AtomicUsize,
    inbound_events: AtomicUsize,
    /// Disconnect/transfer ends this stream; never wait behind obsolete world data.
    urgent: Mutex<Option<Event>>,
    terminal_error: Mutex<Option<String>>,
    /// Latest setting; only the I/O owner chooses the phase-specific packet ID.
    view_distance: AtomicU8,
    main_arm_right: AtomicBool,
    /// Options language (`en_us` style); the ClientInformation locale.
    language: Mutex<Arc<str>>,
}
/// The Options the server learns through ClientInformation; the I/O owner resends
/// ClientInformation whenever the published value differs from the last one sent.
#[derive(Clone, PartialEq, Eq)]
struct ClientSettings {
    view_distance: u8,
    main_arm_right: bool,
    language: Arc<str>,
}
impl ConnectionState {
    fn client_settings(&self) -> ClientSettings {
        ClientSettings {
            view_distance: self.view_distance.load(Ordering::Acquire),
            main_arm_right: self.main_arm_right.load(Ordering::Acquire),
            language: Arc::clone(&self.language.lock()),
        }
    }
}
impl ConnectionState {
    fn publish(&self, events: &Sender<Event>, event: Event) -> Result<bool> {
        let bytes = event.queued_bytes();
        let previous = self.inbound_bytes.fetch_add(bytes, Ordering::AcqRel);
        if previous + bytes > MAX_INBOUND_BACKLOG_BYTES {
            self.inbound_bytes.fetch_sub(bytes, Ordering::AcqRel);
            return Err("inbound event backlog exceeded 64 MiB: session consumer stalled".into());
        }
        let pending = self.inbound_events.fetch_add(1, Ordering::AcqRel);
        events.send(event).map_err(|_| {
            self.inbound_bytes.fetch_sub(bytes, Ordering::AcqRel);
            self.inbound_events.fetch_sub(1, Ordering::AcqRel);
            "session gone".to_string()
        })?;
        Ok(pending == 0)
    }
}
pub struct Network {
    incoming: Receiver<Event>,
    outgoing: mpsc::Sender<(i32, Vec<u8>)>,
    state: Arc<ConnectionState>,
    socket: Option<TcpStream>,
    #[cfg(windows)]
    worker_wake: thread::Thread,
    worker: Option<thread::JoinHandle<()>>,
}
impl Network {
    pub fn connect(
        address: String,
        username: String,
        view_distance: u8,
        main_arm_right: bool,
        language: &str,
        wake: Arc<dyn Fn() + Send + Sync>,
        recording: Option<crate::replay::format::RecordingOptions>,
    ) -> Result<Self> {
        let (send, incoming) = mpsc::channel();
        let (outgoing, receive) = mpsc::channel();
        let state = Arc::new(ConnectionState {
            cancelled: AtomicBool::new(false),
            recording_complete: AtomicBool::new(false),
            outbound_backlog: AtomicUsize::new(0),
            inbound_bytes: AtomicUsize::new(0),
            inbound_events: AtomicUsize::new(0),
            urgent: Mutex::new(None),
            terminal_error: Mutex::new(None),
            view_distance: AtomicU8::new(view_distance),
            main_arm_right: AtomicBool::new(main_arm_right),
            language: Mutex::new(Arc::from(language)),
        });
        let stop = state.clone();
        let endpoint = endpoint(&address)?;
        let addresses: Vec<_> = endpoint
            .to_socket_addrs()
            .map_err(|e| e.to_string())?
            .take(8)
            .collect();
        let addr = *addresses.first().ok_or("address resolved no targets")?;
        let socket =
            TcpStream::connect_timeout(&addr, Duration::from_secs(5)).map_err(|e| e.to_string())?;
        // Winsock says a timed-out blocking recv leaves the connection in an
        // indeterminate state. Windows uses a blocking reader instead of polling
        // SO_RCVTIMEO; the Linux I/O path is unchanged.
        #[cfg(not(windows))]
        socket
            .set_read_timeout(Some(Duration::from_millis(10)))
            .map_err(|e| e.to_string())?;
        socket
            .set_write_timeout(Some(Duration::from_secs(2)))
            .map_err(|e| e.to_string())?;
        socket.set_nodelay(true).map_err(|e| e.to_string())?;
        let control = socket.try_clone().map_err(|e| e.to_string())?;
        let recorder = recording
            .map(crate::replay::format::Recorder::start)
            .transpose()?;
        let worker = thread::Builder::new()
            .name("minecraft-io".into())
            .spawn(move || {
                let result = run(
                    socket,
                    ServerEndpoint { addr, endpoint },
                    username,
                    &send,
                    &receive,
                    &stop,
                    wake.as_ref(),
                    recorder.as_ref(),
                );
                let result = match recorder {
                    Some(recorder) => {
                        let completion = recorder.finish(
                            stop.recording_complete.load(Ordering::Acquire),
                            result.as_ref().err().map(String::as_str),
                        );
                        result.and(completion)
                    }
                    None => result,
                };
                if let Err(e) = result {
                    *stop.terminal_error.lock() = Some(e);
                    wake();
                }
            })
            .map_err(|e| e.to_string())?;
        #[cfg(windows)]
        let worker_wake = worker.thread().clone();
        Ok(Self {
            incoming,
            outgoing,
            state,
            socket: Some(control),
            #[cfg(windows)]
            worker_wake,
            worker: Some(worker),
        })
    }
    pub fn try_recv(&self) -> Result<Event, mpsc::TryRecvError> {
        if let Some(event) = self.state.urgent.lock().take() {
            return Ok(event);
        }
        match self.incoming.try_recv() {
            Ok(event) => {
                self.state
                    .inbound_bytes
                    .fetch_sub(event.queued_bytes(), Ordering::AcqRel);
                self.state.inbound_events.fetch_sub(1, Ordering::AcqRel);
                Ok(event)
            }
            Err(error) => match self.state.terminal_error.lock().take() {
                Some(error) => Ok(Event::Error(error)),
                None => Err(error),
            },
        }
    }
    /// A frame drains this snapshot, not an endless stream from a busy peer.
    pub(crate) fn pending_events(&self) -> usize {
        self.state.inbound_events.load(Ordering::Acquire)
            + usize::from(self.state.urgent.lock().is_some())
    }
    pub fn send(&self, id: i32, body: Vec<u8>) -> Result<()> {
        // Never fails because of a transient burst; only a stalled writer is fatal.
        let state = &self.state;
        if state.outbound_backlog.fetch_add(1, Ordering::AcqRel) >= MAX_OUTBOUND_BACKLOG {
            state.outbound_backlog.fetch_sub(1, Ordering::AcqRel);
            return Err("outbound backlog exceeded: network writer stalled".into());
        }
        if self.outgoing.send((id, body)).is_err() {
            state.outbound_backlog.fetch_sub(1, Ordering::AcqRel);
            // The I/O owner can end on the very packet that carries the server's kick: a send
            // that races that end must not replace the reason with a local transport text
            // (NATIVE-KICK-REASON-BROKEN-PIPE). The published terminal packet decides the
            // session in the next frame; the command queued here is dropped with the writer.
            if state.urgent.lock().is_some() {
                return Ok(());
            }
            return Err(state
                .terminal_error
                .lock()
                .clone()
                .unwrap_or_else(|| "outbound queue closed: network thread ended".to_string()));
        }
        #[cfg(windows)]
        self.worker_wake.unpark();
        Ok(())
    }

    /// Publish a setting; the I/O owner sends the proper Configuration/Play form.
    pub fn set_view_distance(&self, view_distance: u8) {
        self.state
            .view_distance
            .store(view_distance, Ordering::Release);
        #[cfg(windows)]
        self.worker_wake.unpark();
    }

    pub fn set_main_arm_right(&self, right: bool) {
        self.state.main_arm_right.store(right, Ordering::Release);
        #[cfg(windows)]
        self.worker_wake.unpark();
    }

    pub fn set_language(&self, language: &str) {
        {
            let mut current = self.state.language.lock();
            if &**current == language {
                return;
            }
            *current = Arc::from(language);
        }
        #[cfg(windows)]
        self.worker_wake.unpark();
    }
    /// Explicit recorder stop: close IO, drain the file worker, then expose its
    /// flush/fsync result. Ordinary live disconnect keeps its nonblocking Drop.
    pub(crate) fn finish_recording(mut self, take_complete: bool) -> Result<()> {
        self.state
            .recording_complete
            .store(take_complete, Ordering::Release);
        self.state.cancelled.store(true, Ordering::Release);
        if let Some(socket) = &self.socket {
            let _ = socket.shutdown(Shutdown::Both);
        }
        #[cfg(windows)]
        self.worker_wake.unpark();
        if let Some(worker) = self.worker.take() {
            worker.join().map_err(|_| "network worker panicked")?;
        }
        match self.state.terminal_error.lock().take() {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }
}
impl Drop for Network {
    fn drop(&mut self) {
        self.state.cancelled.store(true, Ordering::Release);
        if let Some(socket) = self.socket.take() {
            let _ = socket.shutdown(Shutdown::Both);
            #[cfg(windows)]
            self.worker_wake.unpark();
        }
    }
}
fn endpoint(s: &str) -> Result<String> {
    if s.is_empty() || s.len() > 255 {
        return Err("invalid server address".into());
    }
    if s.starts_with('[') {
        Ok(if s.contains("]:") {
            s.into()
        } else {
            format!("{s}:25565")
        })
    } else if s.matches(':').count() == 0 {
        Ok(format!("{s}:25565"))
    } else if s.matches(':').count() == 1 {
        Ok(s.into())
    } else {
        Ok(format!("[{s}]:25565"))
    }
}
fn handshake(endpoint: &str, port: u16, next: i32) -> Vec<u8> {
    let mut w = Writer::default();
    w.var(777);
    let host = if endpoint.starts_with('[') {
        endpoint.split(']').next().unwrap().trim_start_matches('[')
    } else {
        endpoint.split(':').next().unwrap()
    };
    w.string(host);
    w.0.extend(port.to_be_bytes());
    w.var(next);
    w.0
}
/// Write every queued session packet. The I/O owner calls this between reads
/// and between delivered events so inbound floods cannot starve outbound.
///
/// A transport write failure is *latched*, never returned at once: the server
/// may already have sent a Play Disconnect into the receive buffer, and that
/// reason is what the player must see (NATIVE-KICK-REASON-BROKEN-PIPE). The
/// queue is still drained so backpressure and cancellation keep working.
fn flush_outbound(
    socket: &mut TcpStream,
    commands: &Receiver<(i32, Vec<u8>)>,
    state: &ConnectionState,
    threshold: Option<usize>,
    failure: &mut Option<String>,
) {
    while let Ok((id, body)) = commands.try_recv() {
        state.outbound_backlog.fetch_sub(1, Ordering::AcqRel);
        send(socket, failure, id, &body, threshold);
    }
}
/// One outbound write that cannot end the session by itself: its error is
/// remembered and the I/O owner keeps reading inbound packets.
fn send(
    socket: &mut TcpStream,
    failure: &mut Option<String>,
    id: i32,
    body: &[u8],
    threshold: Option<usize>,
) {
    if failure.is_none()
        && let Err(error) = write(socket, id, body, threshold)
    {
        *failure = Some(error);
    }
}
fn write(socket: &mut TcpStream, id: i32, body: &[u8], threshold: Option<usize>) -> Result<()> {
    socket
        .write_all(&frame(id, body, threshold)?)
        .map_err(|e| e.to_string())
}
/// One bounded handoff, with no socket timeout or idle polling. Dropping the
/// receiver releases backpressure; shutdown plus cancellation releases recv.
#[cfg(any(windows, test))]
struct BlockingReader {
    incoming: Option<Receiver<std::io::Result<ReadChunk>>>,
    socket: Arc<TcpStream>,
    worker: Option<thread::JoinHandle<()>>,
}
#[cfg(any(windows, test))]
struct ReadChunk {
    bytes: [u8; 8192],
    len: usize,
}
#[cfg(any(windows, test))]
impl BlockingReader {
    fn start(socket: &TcpStream, owner: thread::Thread) -> std::io::Result<Self> {
        let control = Arc::new(socket.try_clone()?);
        let input = control.clone();
        let (send, incoming) = mpsc::sync_channel(1);
        let worker = thread::Builder::new()
            .name("minecraft-read".into())
            .spawn(move || {
                let mut input = input.as_ref();
                loop {
                    let mut chunk = ReadChunk {
                        bytes: [0; 8192],
                        len: 0,
                    };
                    let result = loop {
                        match input.read(&mut chunk.bytes) {
                            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {
                                continue;
                            }
                            result => break result,
                        }
                    };
                    let terminal = !matches!(result, Ok(n) if n > 0);
                    let message = result.map(|len| {
                        chunk.len = len;
                        chunk
                    });
                    if send.send(message).is_err() {
                        break;
                    }
                    owner.unpark();
                    if terminal {
                        break;
                    }
                }
            })?;
        Ok(Self {
            incoming: Some(incoming),
            socket: control,
            worker: Some(worker),
        })
    }

    fn shutdown(&self) {
        let _ = self.socket.shutdown(Shutdown::Both);
        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawSocket;
            #[link(name = "kernel32")]
            unsafe extern "system" {
                fn CancelIoEx(
                    socket: *mut std::ffi::c_void,
                    overlapped: *mut std::ffi::c_void,
                ) -> i32;
            }
            // Winsock shutdown prevents new reads but does not release a recv
            // already blocked on another thread. Cancel its pending I/O on the
            // exact reader handle, not a duplicated socket or the writer.
            // SAFETY: the Arc keeps this socket handle alive through cancellation
            // and reader join; null OVERLAPPED cancels all I/O on that handle.
            unsafe {
                CancelIoEx(self.socket.as_raw_socket() as *mut _, std::ptr::null_mut());
            }
        }
    }

    fn try_read(&self, buffer: &mut Vec<u8>) -> Result<()> {
        match self.incoming.as_ref().expect("reader alive").try_recv() {
            Ok(Ok(chunk)) if chunk.len > 0 => {
                if buffer.len() + chunk.len > MAX_FRAME + 5 {
                    return Err("network buffer bound".into());
                }
                buffer.extend_from_slice(&chunk.bytes[..chunk.len]);
                Ok(())
            }
            Ok(Ok(_)) | Err(mpsc::TryRecvError::Disconnected) => {
                Err("server closed connection".into())
            }
            Ok(Err(error)) => Err(format!("server read: {error}")),
            Err(mpsc::TryRecvError::Empty) => Ok(()),
        }
    }
}
#[cfg(any(windows, test))]
impl Drop for BlockingReader {
    fn drop(&mut self) {
        self.shutdown();
        drop(self.incoming.take());
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

struct ServerEndpoint {
    addr: std::net::SocketAddr,
    endpoint: String,
}

fn run(
    mut socket: TcpStream,
    server: ServerEndpoint,
    username: String,
    events: &Sender<Event>,
    commands: &Receiver<(i32, Vec<u8>)>,
    state: &ConnectionState,
    wake: &(dyn Fn() + Send + Sync),
    recorder: Option<&crate::replay::format::Recorder>,
) -> Result<()> {
    let ServerEndpoint { addr, endpoint } = server;
    // Status uses its own connection, so its bytes cannot cross login framing.
    let mut status =
        TcpStream::connect_timeout(&addr, Duration::from_secs(3)).map_err(|e| e.to_string())?;
    status
        .set_read_timeout(Some(Duration::from_secs(3)))
        .map_err(|e| e.to_string())?;
    write(&mut status, 0, &handshake(&endpoint, addr.port(), 1), None)?;
    write(&mut status, 0, &[], None)?;
    let mut bytes = Vec::new();
    let mut tmp = [0; 8192];
    loop {
        let n = status.read(&mut tmp).map_err(|e| e.to_string())?;
        if n == 0 {
            return Err("status peer closed".into());
        }
        bytes.extend_from_slice(&tmp[..n]);
        if bytes.len() > MAX_FRAME {
            return Err("status buffer bound".into());
        }
        if let Some((id, body)) = extract(&mut bytes, None)? {
            if id != 0 {
                return Err("unexpected status packet".into());
            }
            let mut r = Reader::new(&body);
            let text = r.string(32767)?;
            r.done()?;
            let v: serde_json::Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
            if v["version"]["protocol"].as_i64() != Some(777) {
                let version = &v["version"];
                let name = version["name"].as_str().unwrap_or("unknown version");
                let protocol = version["protocol"].as_i64().map_or_else(
                    || "unknown protocol".to_owned(),
                    |n| format!("protocol {n}"),
                );
                return Err(format!(
                    "Incompatible server version: {name} ({protocol}). This client supports Minecraft {} (protocol 777).",
                    crate::singleplayer::GAME_VERSION
                ));
            }
            state.publish(events, Event::Status(v))?;
            wake();
            break;
        }
    }
    write(&mut socket, 0, &handshake(&endpoint, addr.port(), 2), None)?;
    let mut login = Writer::default();
    login.string(&username);
    login.0.extend(offline_uuid(&username));
    write(&mut socket, login::serverbound::HELLO, &login.0, None)?;
    let mut phase = Phase::Login;
    let mut compression = None;
    let mut buffer = Vec::with_capacity(65536);
    let mut advertised_settings = None;
    #[cfg(windows)]
    let reader = BlockingReader::start(&socket, thread::current()).map_err(|e| e.to_string())?;
    // A transport write failure never ends the session by itself: the reason
    // the server sent is processed first (`send`/`flush_outbound` latch it).
    let mut write_failure: Option<String> = None;
    while !state.cancelled.load(Ordering::Acquire) {
        flush_outbound(
            &mut socket,
            commands,
            state,
            compression,
            &mut write_failure,
        );
        let settings = state.client_settings();
        if phase != Phase::Login && advertised_settings.as_ref() != Some(&settings) {
            let id = if phase == Phase::Configuration {
                configuration::serverbound::CLIENT_INFORMATION
            } else {
                play::serverbound::CLIENT_INFORMATION
            };
            send(
                &mut socket,
                &mut write_failure,
                id,
                &client_information(&settings),
                compression,
            );
            advertised_settings = Some(settings);
        }
        // Tap every decoded incoming packet once before the Login/Configuration
        // state machine and the terminal/ordinary Event::Packet handoff below.
        // Status is a separate connection, not part of the recorded session.
        while let Some((id, body)) = super::extract_observed(&mut buffer, compression, |bytes| {
            recorder.map_or(Ok(()), |recorder| recorder.packet(bytes))
        })? {
            flush_outbound(
                &mut socket,
                commands,
                state,
                compression,
                &mut write_failure,
            );
            let original = phase;
            let settings = state.client_settings();
            if phase == Phase::Login {
                match id {
                    login::clientbound::HELLO => return Err("online-mode encryption requires official authentication; offline profile refused".into()),
                    login::clientbound::LOGIN_COMPRESSION => {
                        let mut r = Reader::new(&body);
                        let threshold = r.count(MAX_FRAME)?;
                        r.done()?;
                        compression = Some(threshold);
                    }
                    login::clientbound::LOGIN_FINISHED => {
                        send(&mut socket, &mut write_failure, login::serverbound::LOGIN_ACKNOWLEDGED, &[], compression);
                        phase = Phase::Configuration;
                        send(&mut socket, &mut write_failure, configuration::serverbound::CLIENT_INFORMATION, &client_information(&settings), compression);
                        advertised_settings = Some(settings.clone());
                    }
                    login::clientbound::CUSTOM_QUERY => {
                        let mut r = Reader::new(&body);
                        let query = r.var()?;
                        let _channel = r.string(32767)?;
                        let mut w = Writer::default();
                        w.var(query);
                        w.byte(0);
                        send(&mut socket, &mut write_failure, login::serverbound::CUSTOM_QUERY_ANSWER, &w.0, compression);
                    }
                    login::clientbound::COOKIE_REQUEST => {
                        let mut r = Reader::new(&body);
                        let key = r.string(32767)?;
                        let mut w = Writer::default();
                        w.string(&key);
                        w.byte(0);
                        send(&mut socket, &mut write_failure, login::serverbound::COOKIE_RESPONSE, &w.0, compression);
                    }
                    login::clientbound::LOGIN_DISCONNECT => {}
                    _ => return Err(format!("unknown mandatory Login packet {id}")),
                }
            }
            if original == Phase::Configuration {
                match id {
                    configuration::clientbound::FINISH_CONFIGURATION => {
                        send(
                            &mut socket,
                            &mut write_failure,
                            configuration::serverbound::FINISH_CONFIGURATION,
                            &[],
                            compression,
                        );
                        phase = Phase::Play
                    }
                    configuration::clientbound::KEEP_ALIVE => send(
                        &mut socket,
                        &mut write_failure,
                        configuration::serverbound::KEEP_ALIVE,
                        &body,
                        compression,
                    ),
                    configuration::clientbound::PING => send(
                        &mut socket,
                        &mut write_failure,
                        configuration::serverbound::PONG,
                        &body,
                        compression,
                    ),
                    configuration::clientbound::SELECT_KNOWN_PACKS => send(
                        &mut socket,
                        &mut write_failure,
                        configuration::serverbound::SELECT_KNOWN_PACKS,
                        &[0],
                        compression,
                    ),
                    // A Loader probe is answered here, in packet order, so the hello
                    // is written before the KnownPacks reply the server waits behind.
                    configuration::clientbound::CUSTOM_PAYLOAD if matches!(Reader::new(&body).string(32767), Ok(ref channel) if channel == "krasnokamen:loader/probe") =>
                    {
                        let mut w = Writer::default();
                        w.string("krasnokamen:loader/hello");
                        send(
                            &mut socket,
                            &mut write_failure,
                            configuration::serverbound::CUSTOM_PAYLOAD,
                            &w.0,
                            compression,
                        )
                    }
                    configuration::clientbound::COOKIE_REQUEST => {
                        let mut r = Reader::new(&body);
                        let key = r.string(32767)?;
                        let mut w = Writer::default();
                        w.string(&key);
                        w.byte(0);
                        send(
                            &mut socket,
                            &mut write_failure,
                            configuration::serverbound::COOKIE_RESPONSE,
                            &w.0,
                            compression,
                        )
                    }
                    _ => {}
                }
            }
            if original == Phase::Play {
                match id {
                    play::clientbound::KEEP_ALIVE => send(
                        &mut socket,
                        &mut write_failure,
                        play::serverbound::KEEP_ALIVE,
                        &body,
                        compression,
                    ),
                    play::clientbound::PING => send(
                        &mut socket,
                        &mut write_failure,
                        play::serverbound::PONG,
                        &body,
                        compression,
                    ),
                    play::clientbound::START_CONFIGURATION => {
                        send(
                            &mut socket,
                            &mut write_failure,
                            play::serverbound::CONFIGURATION_ACKNOWLEDGED,
                            &[],
                            compression,
                        );
                        phase = Phase::Configuration;
                        send(
                            &mut socket,
                            &mut write_failure,
                            configuration::serverbound::CLIENT_INFORMATION,
                            &client_information(&settings),
                            compression,
                        );
                        advertised_settings = Some(settings.clone());
                    }
                    _ => {}
                }
            }
            let terminal = matches!(
                (original, id),
                (Phase::Login, login::clientbound::LOGIN_DISCONNECT)
                    | (
                        Phase::Configuration,
                        configuration::clientbound::DISCONNECT
                            | configuration::clientbound::TRANSFER
                    )
                    | (
                        Phase::Play,
                        play::clientbound::DISCONNECT | play::clientbound::TRANSFER
                    )
            );
            if terminal {
                *state.urgent.lock() = Some(Event::Packet(original, id, body));
                wake();
                return Ok(());
            }
            if state.publish(events, Event::Packet(original, id, body))? {
                wake();
            }
        }
        #[cfg(windows)]
        {
            // park retains an unpark token: an arrival between draining commands
            // and parking cannot be lost. Reads, sends, settings and Drop wake us.
            thread::park();
            if state.cancelled.load(Ordering::Acquire) {
                break;
            }
            if let Err(error) = reader.try_read(&mut buffer) {
                return Err(write_failure.take().unwrap_or(error));
            }
        }
        #[cfg(not(windows))]
        match socket.read(&mut tmp) {
            Ok(0) if state.cancelled.load(Ordering::Acquire) => break,
            // A clean close after a failed write keeps the write's message; a
            // transport reset is reported as what it is, not as a local write
            // failure that happened to come first.
            Ok(0) => {
                return Err(write_failure
                    .take()
                    .unwrap_or_else(|| "server closed connection".into()));
            }
            Ok(n) => {
                if buffer.len() + n > MAX_FRAME + 5 {
                    return Err("network buffer bound".into());
                }
                buffer.extend_from_slice(&tmp[..n]);
            }
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock
                        | std::io::ErrorKind::TimedOut
                        | std::io::ErrorKind::Interrupted
                ) => {}
            Err(_) if state.cancelled.load(Ordering::Acquire) => break,
            Err(e) => return Err(e.to_string()),
        }
    }
    Ok(())
}

fn client_information(settings: &ClientSettings) -> Vec<u8> {
    let mut w = Writer::default();
    w.string(&settings.language);
    w.byte(settings.view_distance);
    w.var(0);
    w.byte(1);
    w.byte(127);
    w.var(i32::from(settings.main_arm_right));
    w.byte(0);
    w.byte(1);
    w.var(0);
    w.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::nbt::Nbt;
    use std::net::TcpListener;
    fn info(view_distance: u8, main_arm_right: bool) -> Vec<u8> {
        info_in("en_us", view_distance, main_arm_right)
    }
    fn info_in(language: &str, view_distance: u8, main_arm_right: bool) -> Vec<u8> {
        client_information(&ClientSettings {
            view_distance,
            main_arm_right,
            language: Arc::from(language),
        })
    }
    fn detached_state(urgent: Option<Event>) -> Arc<ConnectionState> {
        Arc::new(ConnectionState {
            cancelled: AtomicBool::new(false),
            recording_complete: AtomicBool::new(false),
            outbound_backlog: AtomicUsize::new(0),
            inbound_bytes: AtomicUsize::new(0),
            inbound_events: AtomicUsize::new(0),
            urgent: Mutex::new(urgent),
            terminal_error: Mutex::new(None),
            view_distance: AtomicU8::new(8),
            main_arm_right: AtomicBool::new(true),
            language: Mutex::new(Arc::from("en_us")),
        })
    }
    /// A network whose I/O owner has already ended: the command channel's receiver is gone.
    fn detached_network(state: Arc<ConnectionState>) -> Network {
        let (_incoming_tx, incoming) = mpsc::channel();
        let (outgoing, outgoing_rx) = mpsc::channel();
        drop(outgoing_rx);
        Network {
            incoming,
            outgoing,
            state,
            socket: None,
            #[cfg(windows)]
            worker_wake: thread::current(),
            worker: None,
        }
    }
    #[test]
    fn kick_published_before_the_writer_ends_is_not_replaced_by_a_queue_error() {
        // NATIVE-KICK-REASON-BROKEN-PIPE: the owner can end on the packet that carries the
        // server's kick, and the session's own send then loses the race with that end. The
        // reason already published for the next frame is the session's outcome, not the local
        // "outbound queue closed" text.
        let state = detached_state(Some(Event::Packet(
            Phase::Play,
            play::clientbound::DISCONNECT,
            vec![7],
        )));
        let network = detached_network(state);
        network
            .send(0x1e, vec![1, 2, 3])
            .expect("the published kick is the outcome, not a queue error");
        match network.try_recv() {
            Ok(Event::Packet(phase, id, body)) => {
                assert_eq!((phase, id), (Phase::Play, play::clientbound::DISCONNECT));
                assert_eq!(body, vec![7]);
            }
            Ok(_) => panic!("the published kick must be the next event"),
            Err(_) => panic!("the published kick must still be readable"),
        }
    }
    #[test]
    fn a_send_after_a_silent_writer_exit_reports_the_closed_queue() {
        let network = detached_network(detached_state(None));
        assert_eq!(
            network.send(0x1e, vec![1]).unwrap_err(),
            "outbound queue closed: network thread ended"
        );
    }
    #[test]
    fn blocking_reader_idle_shutdown_and_eof_are_terminal() {
        for shutdown in [false, true] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let socket = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            let (peer, _) = listener.accept().unwrap();
            assert_eq!(socket.read_timeout().unwrap(), None);
            let reader = BlockingReader::start(&socket, thread::current()).unwrap();
            // An idle reader neither produces timeout events nor spins on them.
            assert!(matches!(
                reader
                    .incoming
                    .as_ref()
                    .unwrap()
                    .recv_timeout(Duration::from_millis(30)),
                Err(mpsc::RecvTimeoutError::Timeout)
            ));
            if shutdown {
                reader.shutdown();
            } else {
                peer.shutdown(Shutdown::Write).unwrap();
            }
            let result = reader
                .incoming
                .as_ref()
                .unwrap()
                .recv_timeout(Duration::from_secs(5))
                .unwrap();
            match result {
                Ok(chunk) => assert_eq!(chunk.len, 0),
                Err(error) => {
                    assert!(cfg!(windows) && shutdown, "{error}");
                    assert_eq!(error.raw_os_error(), Some(10004), "{error}");
                }
            }
            assert!(matches!(
                reader
                    .incoming
                    .as_ref()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(5)),
                Err(mpsc::RecvTimeoutError::Disconnected)
            ));
            assert_eq!(
                reader.try_read(&mut Vec::new()).unwrap_err(),
                "server closed connection"
            );
        }
    }

    #[test]
    fn blocking_reader_reassembles_partial_frames_and_drop_releases_backpressure() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let socket = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (mut peer, _) = listener.accept().unwrap();
        let reader = BlockingReader::start(&socket, thread::current()).unwrap();
        let encoded = frame(42, &[7; 256], None).unwrap();
        let mut buffer = Vec::new();
        let mut received = 0;
        for fragment in [&encoded[..1], &encoded[1..3], &encoded[3..]] {
            peer.write_all(fragment).unwrap();
            received += fragment.len();
            while buffer.len() < received {
                let chunk = reader
                    .incoming
                    .as_ref()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap()
                    .unwrap();
                assert!(chunk.len > 0);
                buffer.extend_from_slice(&chunk.bytes[..chunk.len]);
            }
            if buffer.len() < encoded.len() {
                assert!(extract(&mut buffer, None).unwrap().is_none());
            }
        }
        assert_eq!(
            extract(&mut buffer, None).unwrap(),
            Some((42, vec![7; 256]))
        );
        assert!(buffer.is_empty());
        // No consumer drains these bytes: Drop must release both recv and send.
        peer.write_all(&[0; 32768]).unwrap();
        drop(reader);
    }

    #[cfg(windows)]
    #[test]
    fn windows_play_socket_never_uses_a_read_timeout() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let network = Network::connect(
            listener.local_addr().unwrap().to_string(),
            "NoTimeout".into(),
            8,
            true,
            "en_us",
            Arc::new(|| {}),
            None,
        )
        .unwrap();
        assert_eq!(
            network.socket.as_ref().unwrap().read_timeout().unwrap(),
            None
        );
    }

    fn read_packet(socket: &mut TcpStream) -> (i32, Vec<u8>) {
        let mut header = Vec::new();
        loop {
            let mut byte = [0];
            socket.read_exact(&mut byte).unwrap();
            header.push(byte[0]);
            assert!(
                header.len() <= 5,
                "fixture received an oversized frame header"
            );
            if byte[0] & 128 == 0 {
                break;
            }
        }
        let size = Reader::new(&header).count(1024).unwrap();
        let mut payload = vec![0; size];
        socket.read_exact(&mut payload).unwrap();
        let mut reader = Reader::new(&payload);
        let id = reader.var().unwrap();
        (id, payload[reader.offset..].to_vec())
    }

    #[test]
    fn client_information_encodes_configured_radius() {
        // Regression: UI distance and the Configuration wire byte disagreed.
        for radius in [8u8, 12] {
            let body = info(radius, true);
            let mut expected = vec![5, b'e', b'n', b'_', b'u', b's'];
            expected.push(radius);
            expected.extend([0, 1, 127, 1, 0, 1, 0]);
            assert_eq!(
                body, expected,
                "view-distance byte must echo the configured radius"
            );
        }
    }

    #[test]
    fn client_information_carries_the_chosen_locale() {
        for language in ["en_us", "ru_ru", "zh_cn"] {
            let body = info_in(language, 8, true);
            assert_eq!(Reader::new(&body).string(16).unwrap(), language);
            let mut expected = vec![language.len() as u8];
            expected.extend(language.as_bytes());
            expected.push(8);
            expected.extend([0, 1, 127, 1, 0, 1, 0]);
            assert_eq!(body, expected);
        }
        assert_ne!(info_in("ru_ru", 8, true), info_in("en_us", 8, true));
    }

    #[test]
    fn client_information_encodes_left_and_right_main_arm() {
        let right = info(8, true);
        let left = info(8, false);
        assert_eq!(right[10], 1);
        assert_eq!(left[10], 0);
    }

    #[test]
    fn wrong_version_reports_readable_client_and_server_versions() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let peer = thread::spawn(move || {
            let (_login, _) = listener.accept().unwrap();
            let (mut status, _) = listener.accept().unwrap();
            read_packet(&mut status);
            read_packet(&mut status);
            let mut response = Writer::default();
            response.string(r#"{"version":{"name":"1.21.4","protocol":769}}"#);
            write(&mut status, 0, &response.0, None).unwrap();
        });
        let mut network = Network::connect(
            address.to_string(),
            "VersionTest".into(),
            8,
            true,
            "en_us",
            Arc::new(|| {}),
            None,
        )
        .unwrap();
        peer.join().unwrap();
        network.worker.take().unwrap().join().unwrap();
        let Ok(Event::Error(error)) = network.try_recv() else {
            panic!("missing version error")
        };
        assert!(error.contains("26.3"), "{error}");
        assert!(error.contains("1.21.4"), "{error}");
        assert!(!error.contains("{\""), "{error}");
    }

    #[test]
    fn saturated_packet_queue_preserves_terminal_error_once() {
        // Declared protocol-error fixture, not a vanilla compatibility oracle.
        for malformed_frame in [false, true] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap();
            let peer = thread::spawn(move || {
                let (mut login, _) = listener.accept().unwrap();
                let (mut status, _) = listener.accept().unwrap();
                for socket in [&mut login, &mut status] {
                    socket
                        .set_read_timeout(Some(Duration::from_secs(5)))
                        .unwrap();
                    socket
                        .set_write_timeout(Some(Duration::from_secs(5)))
                        .unwrap();
                }
                assert_eq!(read_packet(&mut status).0, 0);
                assert_eq!(read_packet(&mut status), (0, Vec::new()));
                let mut response = Writer::default();
                response.string(r#"{"version":{"protocol":777}}"#);
                write(&mut status, 0, &response.0, None).unwrap();

                assert_eq!(read_packet(&mut login).0, 0);
                assert_eq!(read_packet(&mut login).0, 0);
                let mut success = Writer(vec![0; 16]);
                success.string("TerminalTest");
                success.var(0);
                write(&mut login, 2, &success.0, None).unwrap();
                assert_eq!(read_packet(&mut login), (3, Vec::new()));
                // Configuration ClientInformation must advertise the
                // configured radius (body[6] is the view-distance byte).
                let (info_id, info_body) = read_packet(&mut login);
                assert_eq!(info_id, 0);
                assert_eq!(info_body[6], 8);
                for token in 0i64..14 {
                    write(&mut login, 4, &token.to_be_bytes(), None).unwrap();
                    assert_eq!(read_packet(&mut login), (4, token.to_be_bytes().to_vec()));
                }
                if malformed_frame {
                    let mut invalid = Writer::default();
                    invalid.var(-1);
                    login.write_all(&invalid.0).unwrap();
                }
                login.shutdown(Shutdown::Write).unwrap();
            });
            let mut network = Network::connect(
                address.to_string(),
                "TerminalTest".into(),
                8,
                true,
                "en_us",
                Arc::new(|| {}),
                None,
            )
            .unwrap();
            peer.join().unwrap();
            // Joining the real I/O worker proves all 16 sends completed and
            // termination ran while no consumer had freed a queue slot.
            network.worker.take().unwrap().join().unwrap();
            let expected_error = if malformed_frame {
                "frame length bound"
            } else {
                "server closed connection"
            };
            assert_eq!(network.send(0, Vec::new()).unwrap_err(), expected_error);
            assert!(matches!(
                network.try_recv(),
                Ok(Event::Status(status)) if status["version"]["protocol"] == 777
            ));
            assert!(matches!(
                network.try_recv(),
                Ok(Event::Packet(Phase::Login, 2, body)) if {
                    let mut expected = Writer(vec![0; 16]);
                    expected.string("TerminalTest");
                    expected.var(0);
                    body == expected.0
                }
            ));
            for token in 0i64..14 {
                assert!(matches!(
                    network.try_recv(),
                    Ok(Event::Packet(Phase::Configuration, 4, body))
                        if body == token.to_be_bytes()
                ));
            }
            let expected_error = if malformed_frame {
                "frame length bound"
            } else {
                "server closed connection"
            };
            assert!(
                matches!(
                    network.try_recv(),
                    Ok(Event::Error(error)) if error == expected_error
                ),
                "terminal error was lost behind the saturated packet queue"
            );
            for _ in 0..2 {
                assert!(matches!(
                    network.try_recv(),
                    Err(mpsc::TryRecvError::Disconnected)
                ));
            }
        }
    }

    #[test]
    fn radius_updates_use_the_workers_current_wire_phase() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (ready, stages) = mpsc::channel();
        let peer = thread::spawn(move || {
            let (mut login, _) = listener.accept().unwrap();
            let (mut status, _) = listener.accept().unwrap();
            for socket in [&mut login, &mut status] {
                socket
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                socket
                    .set_write_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
            }
            assert_eq!(read_packet(&mut status).0, 0);
            assert_eq!(read_packet(&mut status), (0, Vec::new()));
            let mut response = Writer::default();
            response.string(r#"{"version":{"protocol":777}}"#);
            write(&mut status, 0, &response.0, None).unwrap();
            assert_eq!(read_packet(&mut login).0, 0);
            assert_eq!(read_packet(&mut login).0, 0);
            let mut success = Writer(vec![0; 16]);
            success.string("RadiusTest");
            success.var(0);
            write(&mut login, 2, &success.0, None).unwrap();
            assert_eq!(read_packet(&mut login), (3, Vec::new()));
            assert_eq!(read_packet(&mut login), (0, info(8, true)));

            ready.send(Phase::Configuration).unwrap();
            assert_eq!(read_packet(&mut login), (0, info(12, true)));
            write(&mut login, 3, &[], None).unwrap();
            assert_eq!(read_packet(&mut login), (3, Vec::new()));
            ready.send(Phase::Play).unwrap();
            assert_eq!(read_packet(&mut login), (0x0e, info(32, true)));
            ready.send(Phase::Play).unwrap();
            assert_eq!(read_packet(&mut login), (0x0e, info(32, false)));
            // Vanilla resends ClientInformation on an Options change: the language too.
            ready.send(Phase::Play).unwrap();
            assert_eq!(read_packet(&mut login), (0x0e, info_in("ru_ru", 32, false)));

            // A reconfiguration must use the latest published radius, not the
            // startup value and not the session owner's potentially stale phase.
            write(&mut login, 120, &[], None).unwrap();
            assert_eq!(read_packet(&mut login), (16, Vec::new()));
            assert_eq!(read_packet(&mut login), (0, info_in("ru_ru", 32, false)));
            login.shutdown(Shutdown::Write).unwrap();
        });
        let mut network = Network::connect(
            address.to_string(),
            "RadiusTest".into(),
            8,
            true,
            "en_us",
            Arc::new(|| {}),
            None,
        )
        .unwrap();
        assert_eq!(
            stages.recv_timeout(Duration::from_secs(5)).unwrap(),
            Phase::Configuration
        );
        network.set_view_distance(12);
        assert_eq!(
            stages.recv_timeout(Duration::from_secs(5)).unwrap(),
            Phase::Play
        );
        network.set_view_distance(32);
        assert_eq!(
            stages.recv_timeout(Duration::from_secs(5)).unwrap(),
            Phase::Play
        );
        network.set_main_arm_right(false);
        assert_eq!(
            stages.recv_timeout(Duration::from_secs(5)).unwrap(),
            Phase::Play
        );
        network.set_language("ru_ru");
        peer.join().unwrap();
        network.worker.take().unwrap().join().unwrap();
    }

    #[test]
    fn outbound_burst_while_the_io_owner_is_busy_is_buffered_not_fatal() {
        // Regression: more than 128 packets queued while the I/O owner was busy
        // ended a live session with "outbound queue unavailable: sending on a
        // full channel". Nothing accepts the sockets, so the owner cannot drain.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let network = Network::connect(
            listener.local_addr().unwrap().to_string(),
            "Burst".into(),
            8,
            true,
            "en_us",
            Arc::new(|| {}),
            None,
        )
        .unwrap();
        for _ in 0..1000 {
            network.send(0x1e, vec![0; 8]).unwrap();
        }
    }

    #[test]
    fn inbound_byte_limit_releases_capacity_and_never_blocks() {
        let (send, incoming) = mpsc::channel();
        let (outgoing, _) = mpsc::channel();
        let network = Network {
            incoming,
            outgoing,
            state: Arc::new(ConnectionState {
                cancelled: AtomicBool::new(false),
                recording_complete: AtomicBool::new(false),
                outbound_backlog: AtomicUsize::new(0),
                inbound_bytes: AtomicUsize::new(0),
                inbound_events: AtomicUsize::new(0),
                urgent: Mutex::new(None),
                terminal_error: Mutex::new(None),
                view_distance: AtomicU8::new(8),
                main_arm_right: AtomicBool::new(true),
                language: Mutex::new(Arc::from("en_us")),
            }),
            socket: None,
            #[cfg(windows)]
            worker_wake: thread::current(),
            worker: None,
        };
        for index in 0..7 {
            assert_eq!(
                network
                    .state
                    .publish(&send, Event::Packet(Phase::Play, 8, vec![0; MAX_FRAME]))
                    .unwrap(),
                index == 0,
                "wake only the transition from an empty queue"
            );
        }
        let bytes = network.state.inbound_bytes.load(Ordering::Acquire);
        assert!(
            network
                .state
                .publish(&send, Event::Packet(Phase::Play, 8, vec![0; MAX_FRAME]))
                .unwrap_err()
                .contains("inbound event backlog exceeded")
        );
        assert_eq!(network.state.inbound_bytes.load(Ordering::Acquire), bytes);
        assert_eq!(network.pending_events(), 7);
        assert!(network.try_recv().is_ok());
        assert!(
            network
                .state
                .publish(&send, Event::Packet(Phase::Play, 8, vec![0; MAX_FRAME]))
                .is_ok()
        );
        for _ in 0..7 {
            assert!(network.try_recv().is_ok());
        }
        assert_eq!(network.pending_events(), 0);
        assert_eq!(network.state.inbound_bytes.load(Ordering::Acquire), 0);
    }

    /// Regression (NATIVE-KICK-REASON-BROKEN-PIPE): the server's Play Disconnect
    /// reason must reach the player even when the client's own write has already
    /// failed. The fixture shuts the client's write half down (a deterministic
    /// EPIPE on the next queued packet) and only then delivers the kick.
    #[test]
    fn kick_reason_survives_a_failed_client_write() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (ready_tx, ready_rx) = mpsc::channel();
        let (go_tx, go_rx) = mpsc::channel();
        let peer = thread::spawn(move || {
            let (mut login, _) = listener.accept().unwrap();
            let (mut status, _) = listener.accept().unwrap();
            for socket in [&mut login, &mut status] {
                socket
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                socket
                    .set_write_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
            }
            read_packet(&mut status);
            read_packet(&mut status);
            let mut response = Writer::default();
            response.string(r#"{"version":{"protocol":777}}"#);
            write(&mut status, 0, &response.0, None).unwrap();
            read_packet(&mut login);
            read_packet(&mut login);
            let mut success = Writer(vec![0; 16]);
            success.string("KickTest");
            success.var(0);
            write(&mut login, 2, &success.0, None).unwrap();
            assert_eq!(read_packet(&mut login).0, 3);
            assert_eq!(read_packet(&mut login).0, 0);
            write(&mut login, 3, &[], None).unwrap();
            assert_eq!(read_packet(&mut login).0, 3);
            ready_tx.send(()).unwrap();
            // Deliver the kick only after the client has queued a packet whose
            // write is guaranteed to fail.
            go_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            let mut reason = Writer::default();
            Nbt::String("You logged in from another location".into())
                .write_root(&mut reason)
                .unwrap();
            write(&mut login, 32, &reason.0, None).unwrap();
        });
        let mut network = Network::connect(
            address.to_string(),
            "KickTest".into(),
            8,
            true,
            "en_us",
            Arc::new(|| {}),
            None,
        )
        .unwrap();
        ready_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        network
            .socket
            .as_ref()
            .expect("holder keeps a socket clone")
            .shutdown(Shutdown::Write)
            .unwrap();
        network.send(0x1e, vec![1, 2, 3]).unwrap();
        go_tx.send(()).unwrap();
        peer.join().unwrap();
        network.worker.take().unwrap().join().unwrap();
        let mut reason = None;
        let mut failure = None;
        while let Ok(event) = network.try_recv() {
            match event {
                Event::Packet(Phase::Play, 32, body) => reason = Some(body),
                Event::Error(error) => failure = Some(error),
                _ => {}
            }
        }
        let reason = reason.expect("the play disconnect packet must be delivered");
        assert_eq!(
            Reader::new(&reason).nbt().unwrap(),
            serde_json::json!("You logged in from another location")
        );
        assert_eq!(
            failure, None,
            "the local write error must not be surfaced as the session failure"
        );
    }

    #[test]
    fn disconnect_and_transfer_bypass_world_backlog() {
        for (phase, id) in [
            (Phase::Configuration, 2),
            (Phase::Configuration, 12),
            (Phase::Play, 32),
            (Phase::Play, 132),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap();
            let peer = thread::spawn(move || {
                let (mut login, _) = listener.accept().unwrap();
                let (mut status, _) = listener.accept().unwrap();
                login
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                read_packet(&mut status);
                read_packet(&mut status);
                let mut response = Writer::default();
                response.string(r#"{"version":{"protocol":777}}"#);
                write(&mut status, 0, &response.0, None).unwrap();
                read_packet(&mut login);
                read_packet(&mut login);
                let mut success = Writer(vec![0; 16]);
                success.string("UrgentTest");
                success.var(0);
                write(&mut login, 2, &success.0, None).unwrap();
                assert_eq!(read_packet(&mut login).0, 3);
                assert_eq!(read_packet(&mut login).0, 0);
                for token in 0i64..32 {
                    write(&mut login, 4, &token.to_be_bytes(), None).unwrap();
                    assert_eq!(read_packet(&mut login).0, 4);
                }
                if phase == Phase::Play {
                    write(&mut login, 3, &[], None).unwrap();
                    assert_eq!(read_packet(&mut login).0, 3);
                }
                write(&mut login, id, &[1, 2, 3], None).unwrap();
            });
            let mut network = Network::connect(
                address.to_string(),
                "UrgentTest".into(),
                8,
                true,
                "en_us",
                Arc::new(|| {}),
                None,
            )
            .unwrap();
            peer.join().unwrap();
            network.worker.take().unwrap().join().unwrap();
            assert!(
                matches!(network.try_recv(), Ok(Event::Packet(received, packet_id, body))
                if received == phase && packet_id == id && body == [1, 2, 3])
            );
        }
    }
}
