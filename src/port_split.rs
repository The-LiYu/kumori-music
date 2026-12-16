//! Opt-in, loopback-only TCP port splitting. Inspects one initial marker or
//! standard Minecraft Java handshake when routing, then relays opaque bytes.
//! It never dials an address supplied by a peer or changes either backend's
//! authentication. In particular, the Kumori marker is not an invitation.

use std::{
    collections::HashMap,
    io::{self, Read, Write},
    net::{Ipv4Addr, Shutdown, SocketAddr, SocketAddrV4, TcpListener, TcpStream},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

pub(crate) const KUMORI_PREFACE: &[u8] = b"\x00KUMORI-SPLIT/1\r\n";
const MAX_LINKS: usize = 24;
const MAX_HOST_UNITS: usize = 255;
const MAX_HOST_BYTES: usize = MAX_HOST_UNITS * 3;
const MAX_JAVA_FRAME: usize = 1 + 5 + 3 + MAX_HOST_BYTES + 2 + 1;
const ACCEPT_POLL: Duration = Duration::from_millis(10);
const CLASSIFY_TIMEOUT: Duration = Duration::from_secs(2);
const CONNECT_TIMEOUT: Duration = Duration::from_millis(500);
const STOP_POLL: Duration = Duration::from_millis(4);
const COPY_BUFFER: usize = 16 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Config {
    pub(crate) ingress_port: u16,
    pub(crate) kumori_port: u16,
    pub(crate) java_port: u16,
}

impl Config {
    fn validate(self) -> io::Result<()> {
        let [a, b, c] = [self.ingress_port, self.kumori_port, self.java_port];
        if a == 0 || b == 0 || c == 0 || a == b || b == c || a == c {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "分流监听、Kumori 目标、Minecraft Java 目标须填写三个不同的非零端口。",
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Snapshot {
    pub(crate) running: bool,
    /// All active peers, including connections not yet classified.
    pub(crate) active: usize,
    /// Cumulative successfully connected backends, not logged-in users.
    pub(crate) kumori: u64,
    pub(crate) java: u64,
    pub(crate) rejected: u64,
}

#[derive(Default)]
struct Shared {
    stop: AtomicBool,
    running: AtomicBool,
    kumori: AtomicU64,
    java: AtomicU64,
    rejected: AtomicU64,
    links: Mutex<HashMap<u64, Link>>,
}

struct Link {
    client: TcpStream,
    backend: Option<TcpStream>,
}

impl Shared {
    fn links(&self) -> MutexGuard<'_, HashMap<u64, Link>> {
        self.links.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }

    fn cancel(&self) {
        self.stop.store(true, Ordering::Release);
        for link in self.links().values() {
            let _ = link.client.shutdown(Shutdown::Both);
            if let Some(socket) = &link.backend {
                let _ = socket.shutdown(Shutdown::Both);
            }
        }
    }

    fn reject(&self) {
        self.rejected.fetch_add(1, Ordering::Relaxed);
    }
}

pub(crate) struct Service {
    shared: Arc<Shared>,
    worker: Option<JoinHandle<()>>,
}

impl Service {
    /// Start only a local listener. Does not open a port in a firewall/router,
    /// check the reachability of other machines, or start either backend.
    pub(crate) fn start(config: Config) -> io::Result<Self> {
        config.validate()?;
        let listener = TcpListener::bind(addr(config.ingress_port))?;
        listener.set_nonblocking(true)?;
        let shared = Arc::new(Shared::default());
        shared.running.store(true, Ordering::Release);
        let worker_shared = Arc::clone(&shared);
        let worker = thread::Builder::new()
            .name("kumori-port-split".into())
            .spawn(move || accept_loop(listener, config, worker_shared))?;
        Ok(Self {
            shared,
            worker: Some(worker),
        })
    }

    pub(crate) fn snapshot(&self) -> Snapshot {
        Snapshot {
            running: self.shared.running.load(Ordering::Acquire),
            active: self.shared.links().len(),
            kumori: self.shared.kumori.load(Ordering::Relaxed),
            java: self.shared.java.load(Ordering::Relaxed),
            rejected: self.shared.rejected.load(Ordering::Relaxed),
        }
    }

    /// Synchronously stop listening and close active peers and both backend
    /// directions. No connection or thread survives the listener's owner.
    pub(crate) fn stop(&mut self) {
        if let Some(worker) = self.worker.take() {
            self.shared.cancel();
            let _ = worker.join();
        }
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        self.stop();
    }
}

fn addr(port: u16) -> SocketAddrV4 {
    SocketAddrV4::new(Ipv4Addr::LOCALHOST, port)
}

struct Peer {
    serial: u64,
    shared: Arc<Shared>,
}

impl Drop for Peer {
    fn drop(&mut self) {
        self.shared.links().remove(&self.serial);
    }
}

fn accept_loop(listener: TcpListener, config: Config, shared: Arc<Shared>) {
    let mut threads: Vec<JoinHandle<()>> = Vec::new();
    let mut serial = 0_u64;
    while !shared.stopped() {
        let mut i = 0;
        while i < threads.len() {
            if threads[i].is_finished() {
                let _ = threads.swap_remove(i).join();
            } else {
                i += 1;
            }
        }
        match listener.accept() {
            Ok((client, remote)) => {
                // Every address in the service is literally IPv4 loopback.
                if remote.ip() != Ipv4Addr::LOCALHOST || threads.len() >= MAX_LINKS {
                    shared.reject();
                    continue;
                }
                // Set explicitly rather than relying on inheritance or on
                // Winsock interrupting an already-blocked receive at shutdown.
                if client.set_nonblocking(true).is_err() {
                    shared.reject();
                    continue;
                }
                let Ok(tracked) = client.try_clone() else {
                    shared.reject();
                    continue;
                };
                serial = serial.wrapping_add(1);
                {
                    let mut links = shared.links();
                    if shared.stopped() {
                        break;
                    }
                    links.insert(
                        serial,
                        Link {
                            client: tracked,
                            backend: None,
                        },
                    );
                }
                let peer = Peer {
                    serial,
                    shared: Arc::clone(&shared),
                };
                let deadline = Instant::now() + CLASSIFY_TIMEOUT;
                let thread = thread::Builder::new()
                    .name("kumori-split-peer".into())
                    .spawn(move || {
                        // Keep the registration until all relay threads exit.
                        let _ = serve(client, config, deadline, &peer);
                    });
                match thread {
                    Ok(handle) => threads.push(handle),
                    Err(_) => shared.reject(), // Failed spawn drops the peer's registration.
                }
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(ACCEPT_POLL);
            }
            Err(_) => break,
        }
    }
    drop(listener);
    shared.cancel();
    for worker in threads {
        let _ = worker.join();
    }
    shared.running.store(false, Ordering::Release);
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Route {
    Kumori,
    Java,
}

struct Hello {
    route: Route,
    /// Byte-for-byte beginning of the Java stream; empty for Kumori whose
    /// transport marker is consumed and must not enter its Noise handshake.
    replay: Vec<u8>,
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "无法识别首包，连接未转发。")
}

fn classify_timeout() -> io::Error {
    io::Error::new(io::ErrorKind::TimedOut, "等待分流首包超时。")
}

fn read_before(
    stream: &mut TcpStream,
    mut dst: &mut [u8],
    deadline: Instant,
    shared: &Shared,
) -> io::Result<()> {
    while !dst.is_empty() {
        if shared.stopped() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(classify_timeout());
        }
        match stream.read(dst) {
            Ok(0) => return Err(invalid()),
            Ok(n) => dst = &mut dst[n..],
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(remaining.min(STOP_POLL));
            }
            Err(e) => return Err(e),
        }
    }
    if Instant::now() >= deadline {
        Err(classify_timeout())
    } else {
        Ok(())
    }
}

// Minecraft Java's signed VarInt: a negative i32 takes five bytes. Reject
// redundant encodings as well as values above 32 bits.
fn varint(src: &mut &[u8]) -> Option<i32> {
    let mut value = 0_u32;
    for i in 0..5 {
        let (&byte, rest) = src.split_first()?;
        *src = rest;
        if i == 4 && byte > 0x0f {
            return None;
        }
        value |= u32::from(byte & 0x7f) << (7 * i);
        if byte & 0x80 == 0 {
            return (i == 0 || byte != 0).then_some(value as i32);
        }
    }
    None
}

fn valid_java_handshake(mut frame: &[u8]) -> Option<()> {
    // Standard uncompressed serverbound set_protocol. The advertised server
    // address and port are observed for syntax only, NEVER used for routing.
    if varint(&mut frame)? != 0 {
        return None;
    }
    let version = varint(&mut frame)?;
    let host_len = usize::try_from(varint(&mut frame)?).ok()?;
    if !(1..=MAX_HOST_BYTES).contains(&host_len) {
        return None;
    }
    let (host, after) = frame.split_at_checked(host_len)?;
    let host = std::str::from_utf8(host).ok()?;
    if host.encode_utf16().count() > MAX_HOST_UNITS
        || host.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return None;
    }
    let (port, mut after) = after.split_at_checked(2)?;
    if port == [0, 0] {
        return None;
    }
    let next = varint(&mut after)?;
    (after.is_empty() && matches!(next, 1..=3) && (version >= 0 || (version == -1 && next == 1)))
        .then_some(())
}

fn classify(stream: &mut TcpStream, deadline: Instant, shared: &Shared) -> io::Result<Hello> {
    let mut byte = [0_u8; 1];
    read_before(stream, &mut byte, deadline, shared)?;
    if byte[0] == 0 {
        // A standard Java handshake cannot have a zero-byte body, so this
        // marker cannot collide with a valid positive frame length.
        for wanted in KUMORI_PREFACE.iter().skip(1) {
            read_before(stream, &mut byte, deadline, shared)?;
            if byte[0] != *wanted {
                return Err(invalid());
            }
        }
        return Ok(Hello {
            route: Route::Kumori,
            replay: Vec::new(),
        });
    }
    let mut header = [0_u8; 3];
    let mut used = 1;
    header[0] = byte[0];
    while header[used - 1] & 0x80 != 0 {
        if used == header.len() {
            return Err(invalid());
        }
        read_before(stream, &mut header[used..used + 1], deadline, shared)?;
        used += 1;
    }

    let frame_len = usize::try_from(varint(&mut &header[..used]).ok_or_else(invalid)?)
        .ok()
        .filter(|n| (7..=MAX_JAVA_FRAME).contains(n))
        .ok_or_else(invalid)?;
    let mut replay = vec![0; used + frame_len];
    replay[..used].copy_from_slice(&header[..used]);
    read_before(stream, &mut replay[used..], deadline, shared)?;
    valid_java_handshake(&replay[used..]).ok_or_else(invalid)?;
    Ok(Hello {
        route: Route::Java,
        replay,
    })
}

fn backend_for(config: Config, route: Route) -> SocketAddr {
    addr(match route {
        Route::Kumori => config.kumori_port,
        Route::Java => config.java_port,
    })
    .into()
}

fn prepare(
    mut client: TcpStream,
    config: Config,
    deadline: Instant,
    peer: &Peer,
) -> io::Result<(TcpStream, TcpStream, Route)> {
    let hello = classify(&mut client, deadline, &peer.shared)?;
    if peer.shared.stopped() {
        return Err(io::ErrorKind::Interrupted.into());
    }
    let backend = TcpStream::connect_timeout(&backend_for(config, hello.route), CONNECT_TIMEOUT)?;
    backend.set_nonblocking(true)?;
    {
        let mut links = peer.shared.links();
        if peer.shared.stopped() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        links
            .get_mut(&peer.serial)
            .ok_or_else(|| io::Error::from(io::ErrorKind::Interrupted))?
            .backend = Some(backend.try_clone()?);
    }
    send_buffered(&backend, &hello.replay, &peer.shared)?;
    Ok((client, backend, hello.route))
}

fn serve(client: TcpStream, config: Config, deadline: Instant, peer: &Peer) -> io::Result<()> {
    let (client, backend, route) = match prepare(client, config, deadline, peer) {
        Ok(conn) => conn,
        Err(error) => {
            if !peer.shared.stopped() {
                peer.shared.reject();
            }
            return Err(error);
        }
    };
    match route {
        Route::Kumori => &peer.shared.kumori,
        Route::Java => &peer.shared.java,
    }
    .fetch_add(1, Ordering::Relaxed);

    // Each direction uses one bounded buffer. WouldBlock waits briefly
    // instead of spinning; no read or write can trap stop on a quiet socket.
    // EOF closes only that direction, allowing a reply after half-closing.
    thread::scope(|scope| {
        let upload = thread::Builder::new()
            .name("kumori-split-upstream".into())
            .spawn_scoped(scope, || copy_half(&client, &backend, &peer.shared))?;
        let download = copy_half(&backend, &client, &peer.shared);
        upload
            .join()
            .map_err(|_| io::Error::other("分流连接已关闭。"))?
            .and(download)
    })
}

fn send_buffered(mut socket: &TcpStream, mut bytes: &[u8], shared: &Shared) -> io::Result<()> {
    while !bytes.is_empty() {
        if shared.stopped() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        match socket.write(bytes) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(n) => bytes = &bytes[n..],
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => thread::sleep(STOP_POLL),
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

fn copy_buffered(mut from: &TcpStream, to: &TcpStream, shared: &Shared) -> io::Result<()> {
    let mut buffer = [0; COPY_BUFFER];
    while !shared.stopped() {
        match from.read(&mut buffer) {
            Ok(0) => return Ok(()),
            Ok(n) => send_buffered(to, &buffer[..n], shared)?,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => thread::sleep(STOP_POLL),
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

fn copy_half(from: &TcpStream, to: &TcpStream, shared: &Shared) -> io::Result<()> {
    match copy_buffered(from, to, shared) {
        Ok(()) => {
            let _ = to.shutdown(Shutdown::Write);
            Ok(())
        }
        Err(error) => {
            let _ = from.shutdown(Shutdown::Both);
            let _ = to.shutdown(Shutdown::Both);
            Err(error)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    fn listener() -> TcpListener {
        TcpListener::bind(addr(0)).unwrap()
    }

    fn port(listener: &TcpListener) -> u16 {
        listener.local_addr().unwrap().port()
    }

    fn fixture() -> (Config, TcpListener, TcpListener) {
        let a = listener();
        let b = listener();
        let ingress = listener();
        let c = Config {
            ingress_port: port(&ingress),
            kumori_port: port(&a),
            java_port: port(&b),
        };
        (c, a, b)
    }

    fn wait(mut f: impl FnMut() -> bool) {
        let until = Instant::now() + Duration::from_secs(5);
        while !f() {
            assert!(Instant::now() < until, "loopback fixture did not finish");
            thread::sleep(ACCEPT_POLL);
        }
    }

    fn accept(listener: &TcpListener) -> TcpStream {
        listener.set_nonblocking(true).unwrap();
        let mut result = None;
        wait(|| match listener.accept() {
            Ok((stream, remote)) => {
                assert_eq!(remote.ip(), Ipv4Addr::LOCALHOST);
                result = Some(stream);
                true
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => false,
            Err(e) => panic!("loopback fixture: {e}"),
        });
        let stream = result.unwrap();
        stream.set_nonblocking(false).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        stream
            .set_write_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        stream
    }

    fn dial(config: Config) -> TcpStream {
        let c =
            TcpStream::connect_timeout(&addr(config.ingress_port).into(), Duration::from_secs(2))
                .expect("isolated loopback fixture connect exceeded its budget");
        c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        c.set_write_timeout(Some(Duration::from_secs(5))).unwrap();
        c
    }

    fn append_var(mut n: u32, dst: &mut Vec<u8>) {
        while n >= 128 {
            dst.push((n as u8 & 0x7f) | 0x80);
            n >>= 7;
        }
        dst.push(n as u8);
    }

    fn java_hello(host: &str, version: i32, next: u8) -> Vec<u8> {
        let mut body = vec![0];
        append_var(version as u32, &mut body);
        append_var(host.len() as u32, &mut body);
        body.extend(host.as_bytes());
        // This address/port never determines which local backend is dialled.
        body.extend(25565_u16.to_be_bytes());
        body.push(next);
        let mut packet = Vec::new();
        append_var(body.len() as u32, &mut packet);
        packet.extend(body);
        packet
    }

    #[test]
    fn recognises_standard_java_status_login_and_transfer() {
        for state in 1..=3 {
            let hello = java_hello("java.example.test", 770, state);
            assert_eq!(valid_java_handshake(&hello[1..]), Some(()));
        }
        let unknown_status_version = java_hello("java.example.test", -1, 1);
        assert_eq!(valid_java_handshake(&unknown_status_version[1..]), Some(()));
        let long_host = "é".repeat(MAX_HOST_UNITS);
        let bytes = java_hello(&long_host, 770, 1);
        assert_eq!(valid_java_handshake(&bytes[2..]), Some(()));
        assert_eq!(valid_java_handshake(&[0, 0, 0]), None);
    }

    #[test]
    fn simultaneous_connections_use_only_fixed_backends_and_preserve_eof() {
        let (config, k, j) = fixture();
        let mut split = Service::start(config).unwrap();
        assert!(split.snapshot().running);
        let java = java_hello("hostname.example.test", 770, 2);
        let mut expected = java.clone();
        expected.extend(b"java fixture after handshake");
        let plain = b"kumori opaque fixture";
        let java_peer = thread::spawn(move || {
            let mut server = accept(&j);
            let mut bytes = Vec::new();
            server.read_to_end(&mut bytes).unwrap();
            assert_eq!(bytes, expected);
            server.write_all(b"java backend reply").unwrap();
            server.shutdown(Shutdown::Write).unwrap();
        });
        let kumori_peer = thread::spawn(move || {
            let mut server = accept(&k);
            let mut bytes = Vec::new();
            server.read_to_end(&mut bytes).unwrap();
            assert_eq!(bytes, plain);
            server.write_all(b"kumori backend reply").unwrap();
            server.shutdown(Shutdown::Write).unwrap();
        });
        let mut client_k = dial(config);
        let mut client_j = dial(config);
        client_k.write_all(&KUMORI_PREFACE[..7]).unwrap();
        client_j.write_all(&java[..2]).unwrap();
        client_k.write_all(&KUMORI_PREFACE[7..]).unwrap();
        client_k.write_all(plain).unwrap();
        client_j.write_all(&java[2..]).unwrap();
        client_j.write_all(b"java fixture after handshake").unwrap();
        client_k.shutdown(Shutdown::Write).unwrap();
        client_j.shutdown(Shutdown::Write).unwrap();
        let mut reply_k = Vec::new();
        let mut reply_j = Vec::new();
        client_j.read_to_end(&mut reply_j).unwrap();
        client_k.read_to_end(&mut reply_k).unwrap();
        assert_eq!(reply_k, b"kumori backend reply");
        assert_eq!(reply_j, b"java backend reply");
        java_peer.join().unwrap();
        kumori_peer.join().unwrap();
        wait(|| split.snapshot().active == 0);
        assert_eq!(
            split.snapshot(),
            Snapshot {
                running: true,
                active: 0,
                kumori: 1,
                java: 1,
                rejected: 0
            }
        );
        split.stop();
        assert!(!split.snapshot().running);
    }

    #[test]
    fn invalid_config_and_unclassified_input_never_connect_a_backend() {
        let (config, k, j) = fixture();
        assert!(
            Service::start(Config {
                java_port: config.kumori_port,
                ..config
            })
            .is_err()
        );
        assert!(
            Service::start(Config {
                ingress_port: 0,
                ..config
            })
            .is_err()
        );
        let mut split = Service::start(config).unwrap();
        let mut unrelated = dial(config);
        unrelated.write_all(b"unrelated text").unwrap();
        unrelated.shutdown(Shutdown::Write).unwrap();
        wait(|| split.snapshot().rejected == 1);
        for backend in [&k, &j] {
            backend.set_nonblocking(true).unwrap();
            assert!(matches!(backend.accept(), Err(e) if e.kind() == io::ErrorKind::WouldBlock));
        }
        split.stop();
    }

    #[test]
    fn classification_deadline_is_absolute_and_stop_reaps_tracked_links() {
        let (config, k, _j) = fixture();
        let mut split = Service::start(config).unwrap();
        let mut fragment = dial(config);
        fragment.write_all(&KUMORI_PREFACE[..1]).unwrap();
        wait(|| split.snapshot().active == 1);
        let start = Instant::now();
        thread::sleep(Duration::from_millis(1400));
        fragment.write_all(&KUMORI_PREFACE[1..2]).unwrap();
        wait(|| split.snapshot().rejected == 1);
        assert!(start.elapsed() < CLASSIFY_TIMEOUT + Duration::from_secs(1));
        let mut active = dial(config);
        active.write_all(KUMORI_PREFACE).unwrap();
        let mut backend = accept(&k);
        let unfinished = dial(config);
        wait(|| split.snapshot().active == 2 && split.snapshot().kumori == 1);
        let shutdown_started = Instant::now();
        split.stop();
        let shutdown_elapsed = shutdown_started.elapsed();
        assert!(
            shutdown_elapsed < Duration::from_secs(8),
            "stopping the port splitter took {shutdown_elapsed:?}"
        );
        assert!(!split.snapshot().running && split.snapshot().active == 0);
        let connect_probe_started = Instant::now();
        assert!(!try_dial(config));
        let connect_probe_elapsed = connect_probe_started.elapsed();
        assert!(
            connect_probe_elapsed < Duration::from_secs(3),
            "public-free loopback closed-listener probe took {connect_probe_elapsed:?}"
        );
        let closed = |stream: &mut TcpStream| match stream.read(&mut [0_u8; 1]) {
            Ok(0) => true,
            Err(e) => matches!(
                e.kind(),
                io::ErrorKind::ConnectionReset
                    | io::ErrorKind::ConnectionAborted
                    | io::ErrorKind::BrokenPipe
                    | io::ErrorKind::NotConnected
            ),
            Ok(_) => false,
        };
        assert!(
            closed(&mut backend),
            "backend must observe actual close, not read timeout"
        );
        assert!(
            closed(&mut active),
            "active client must observe actual close"
        );
        let mut unfinished = unfinished;
        assert!(
            closed(&mut unfinished),
            "unclassified client must observe actual close"
        );
        split.stop();
    }

    fn try_dial(config: Config) -> bool {
        TcpStream::connect_timeout(&addr(config.ingress_port).into(), CONNECT_TIMEOUT).is_ok()
    }

    #[test]
    fn link_cap_counts_connections_waiting_for_the_first_packet() {
        let (config, _k, _j) = fixture();
        let mut split = Service::start(config).unwrap();
        let mut held = Vec::new();
        for _ in 0..=MAX_LINKS {
            held.push(dial(config));
        }
        wait(|| split.snapshot().active == MAX_LINKS && split.snapshot().rejected == 1);
        split.stop();
        assert_eq!(split.snapshot().active, 0);
        assert!(!try_dial(config));
    }

    #[test]
    fn cancellation_is_bounded_under_backpressure() {
        const DATA: [u8; 32 * 1024] = [17; 32 * 1024];
        let (config, k, _j) = fixture();
        let mut split = Service::start(config).unwrap();
        let mut sender = dial(config);
        sender.write_all(KUMORI_PREFACE).unwrap();
        // This local endpoint accepts but deliberately never reads.
        let mut recv = accept(&k);
        sender.set_nonblocking(true).unwrap();
        let (stalled, backpressure) = mpsc::channel();
        let (finish, status) = mpsc::channel();
        let writer = thread::spawn(move || {
            let until = Instant::now() + Duration::from_secs(8);
            let mut pending = Some(stalled);
            let mut total = 0;
            while total < 32 * 1024 * 1024 && Instant::now() < until {
                match sender.write(&DATA[total % DATA.len()..]) {
                    Ok(0) => break,
                    Ok(n) => total += n,
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                        if let Some(s) = pending.take() {
                            s.send(()).unwrap();
                        }
                        thread::sleep(Duration::from_millis(2));
                    }
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    Err(_) => {
                        finish.send(true).unwrap();
                        return;
                    }
                }
            }
            finish.send(false).unwrap();
        });
        backpressure.recv_timeout(Duration::from_secs(5)).unwrap();
        let start = Instant::now();
        split.stop();
        let elapsed = start.elapsed();
        assert!(
            elapsed < Duration::from_secs(3),
            "backpressure stop took {elapsed:?}"
        );
        assert!(status.recv_timeout(Duration::from_secs(3)).unwrap());
        writer.join().unwrap();
        // A finite amount already written by the relay may precede EOF.
        let mut queued = [0; 8192];
        loop {
            match recv.read(&mut queued) {
                Ok(0) => break,
                Ok(n) => assert!(queued[..n].iter().all(|&b| b == 17)),
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::ConnectionReset
                            | io::ErrorKind::ConnectionAborted
                            | io::ErrorKind::NotConnected
                    ) =>
                {
                    break;
                }
                Err(e) => panic!("unexpected backend close: {e}"),
            }
        }
        assert_eq!(split.snapshot().active, 0);
    }

    #[test]
    fn slow_loopback_receiver_applies_backpressure_and_gets_all_bytes() {
        const CHUNK: [u8; 32 * 1024] = [0x39; 32 * 1024];
        const CHUNKS: usize = 512;
        let (config, k, _j) = fixture();
        let mut split = Service::start(config).unwrap();
        let (resume, hold) = mpsc::channel();
        let (connected, ready) = mpsc::channel();
        let backend = thread::spawn(move || {
            let mut stream = accept(&k);
            connected.send(()).unwrap();
            hold.recv_timeout(Duration::from_secs(5)).unwrap();
            let mut buf = [0; CHUNK.len()];
            for _ in 0..CHUNKS {
                stream.read_exact(&mut buf).unwrap();
                assert_eq!(buf, CHUNK);
            }
            assert_eq!(stream.read(&mut [0]).unwrap(), 0);
            stream.write_all(b"all bytes received").unwrap();
        });

        let mut client = dial(config);
        client.write_all(KUMORI_PREFACE).unwrap();
        ready.recv_timeout(Duration::from_secs(5)).unwrap();
        let (sent, done) = mpsc::channel();
        let feeder = thread::spawn(move || {
            for _ in 0..CHUNKS {
                client.write_all(&CHUNK).unwrap();
            }
            client.shutdown(Shutdown::Write).unwrap();
            sent.send(()).unwrap();
            let mut response = Vec::new();
            client.read_to_end(&mut response).unwrap();
            assert_eq!(response, b"all bytes received");
        });
        assert!(matches!(
            done.recv_timeout(Duration::from_millis(120)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ));
        resume.send(()).unwrap();
        done.recv_timeout(Duration::from_secs(5)).unwrap();
        feeder.join().unwrap();
        backend.join().unwrap();
        split.stop();
    }
}
