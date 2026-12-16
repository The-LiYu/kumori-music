use super::{AudioError, AudioProgress, Cache, Quality};
use rodio::{Decoder, Source};
use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom, Write},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed},
        mpsc::{self, Receiver, TryRecvError},
    },
    thread,
    time::{Duration, Instant},
};
use tempfile::NamedTempFile;

pub(super) const MAX_BYTES: u64 = 96 * 1024 * 1024;
const START_BYTES: u64 = 32 * 1024;
const FLAC_START_BYTES: u64 = 4 * 1024;
const CHUNK: usize = 16 * 1024;
const FRAME_BLOCK: usize = 512;
const PCM_BLOCKS: usize = 16;
const STALL_DEADLINE: Duration = Duration::from_secs(240);
const CANCEL_CHECK: Duration = Duration::from_millis(30);

// A rapid series of skips may leave earlier socket reads waiting on their
// deadlines. Bound those pending requests; playback and prefetch share the cap.
pub(super) struct Connection;
impl Connection {
    pub(super) fn acquire(cancel: &AtomicBool) -> Result<Self, AudioError> {
        while !cancel.load(Relaxed) {
            let active = CONNECTIONS.load(Relaxed);
            if active < 3
                && CONNECTIONS
                    .compare_exchange_weak(active, active + 1, Relaxed, Relaxed)
                    .is_ok()
            {
                return Ok(Self);
            }
            thread::sleep(CANCEL_CHECK);
        }
        Err("已取消播放。".into())
    }
}
static CONNECTIONS: AtomicUsize = AtomicUsize::new(0);

impl Drop for Connection {
    fn drop(&mut self) {
        CONNECTIONS.fetch_sub(1, Relaxed);
    }
}

pub struct CommitCache {
    pub cache: Cache,
    pub user: u64,
    pub song: u64,
    pub quality: Quality,
}

pub enum Prepared {
    File(File, f32),
    Progressive(Progressive),
}

#[derive(Clone, Copy)]
enum End {
    Complete,
    TimedOut,
    Failed(&'static str),
}

impl End {
    fn failure(self) -> Option<&'static str> {
        match self {
            Self::Complete => None,
            Self::TimedOut => Some("音频下载超时，请重试。"),
            Self::Failed(reason) => Some(reason),
        }
    }
}

#[derive(Default)]
struct State {
    bytes: u64,
    end: Option<End>,
}

struct Download {
    file: NamedTempFile,
    state: Mutex<State>,
    changed: Condvar,
    cancelled: Arc<AtomicBool>,
    stop: AtomicBool,
}

impl Download {
    fn cancelled(&self) -> bool {
        self.cancelled.load(Relaxed) || self.stop.load(Relaxed)
    }

    fn wait_for(&self, minimum: Option<u64>) -> Result<u64, AudioError> {
        let mut state = self.state.lock().unwrap();
        loop {
            if self.cancelled() {
                return Err("已取消播放。".into());
            }
            if let Some(end) = state.end {
                return match end {
                    End::Failed(reason) => Err(reason.into()),
                    End::TimedOut => Err(AudioError::TimedOut),
                    End::Complete if state.bytes == 0 => Err(AudioError::Unavailable),
                    End::Complete => Ok(state.bytes),
                };
            }
            if minimum.is_some_and(|min| state.bytes >= min) {
                return Ok(state.bytes);
            }
            state = self.changed.wait_timeout(state, CANCEL_CHECK).unwrap().0;
        }
    }

    fn open(&self) -> Result<File, AudioError> {
        self.file.reopen().map_err(|_| "无法读取临时音频。".into())
    }

    fn complete(&self) -> bool {
        matches!(self.state.lock().unwrap().end, Some(End::Complete))
    }

    fn write(
        &self,
        mut http: Box<dyn Read + Send + Sync>,
        mut file: File,
        expected: Option<u64>,
        cache: Option<CommitCache>,
        progress: Option<Arc<AudioProgress>>,
    ) {
        let started = Instant::now();
        let mut buffer = [0; CHUNK];
        let mut received = 0u64;
        let end = loop {
            if self.cancelled() {
                break End::Failed("已取消播放。");
            }
            if started.elapsed() > STALL_DEADLINE {
                break End::Failed("音频下载用时过长，请重试。");
            }
            let count = match http.read(&mut buffer) {
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                    ) =>
                {
                    break End::TimedOut;
                }
                Err(_) => break End::Failed("音频下载中断，请重试。"),
            };
            if count == 0 {
                break if expected.is_some_and(|n| n != received) {
                    End::Failed("音频下载不完整，请重试。")
                } else {
                    End::Complete
                };
            }
            if self.cancelled() {
                break End::Failed("已取消播放。");
            }
            received += count as u64;
            if received > MAX_BYTES {
                break End::Failed("在线音频超过了 96 MB 的单曲缓存上限。");
            }
            if file.write_all(&buffer[..count]).is_err() {
                break End::Failed("无法写入临时音频。");
            }
            self.state.lock().unwrap().bytes = received;
            if let Some(progress) = &progress {
                progress.mark();
            }
            self.changed.notify_all();
        };
        drop(http);
        self.state.lock().unwrap().end = Some(end);
        self.changed.notify_all();

        // Cache only complete transfers, and read through a distinct file offset
        // so neither decoding nor playback position depends on cache copying.
        if matches!(end, End::Complete)
            && received > 0
            && !self.cancelled()
            && let Some(cache) = cache
            && let Ok(mut raw) = self.open()
        {
            let _ = cache
                .cache
                .put(&mut raw, cache.user, cache.song, cache.quality);
        }
    }
}

struct ReadGrowing {
    file: File,
    download: Arc<Download>,
    cancelled: Arc<AtomicBool>,
    position: u64,
}

impl Read for ReadGrowing {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        if output.is_empty() {
            return Ok(0);
        }
        let mut state = self.download.state.lock().unwrap();
        let available = loop {
            if self.cancelled.load(Relaxed) || self.download.cancelled() {
                return Err(io::ErrorKind::ConnectionAborted.into());
            }
            if state.bytes > self.position {
                break state.bytes - self.position;
            }
            match state.end {
                Some(End::Complete) => return Ok(0),
                Some(End::Failed(_) | End::TimedOut) => {
                    return Err(io::ErrorKind::UnexpectedEof.into());
                }
                None => {
                    state = self
                        .download
                        .changed
                        .wait_timeout(state, CANCEL_CHECK)
                        .unwrap()
                        .0;
                }
            }
        };
        drop(state);

        let limit = output.len().min(available as usize);
        let count = self.file.read(&mut output[..limit])?;
        if count == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        self.position += count as u64;
        Ok(count)
    }
}

impl Seek for ReadGrowing {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let offset = match pos {
            SeekFrom::Start(start) => Some(start),
            SeekFrom::Current(delta) => self.position.checked_add_signed(delta),
            SeekFrom::End(delta) => {
                let state = self.download.state.lock().unwrap();
                if !matches!(state.end, Some(End::Complete)) {
                    return Err(io::ErrorKind::Unsupported.into());
                }
                state.bytes.checked_add_signed(delta)
            }
        }
        .filter(|&offset| offset <= MAX_BYTES)
        .ok_or(io::ErrorKind::InvalidInput)?;
        self.position = self.file.seek(SeekFrom::Start(offset))?;
        Ok(self.position)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Spec {
    channels: u16,
    rate: u32,
}

impl Spec {
    fn from_source(source: &impl Source) -> Result<Self, &'static str> {
        let out = Self {
            channels: source.channels(),
            rate: source.sample_rate(),
        };
        if !(1..=32).contains(&out.channels) || !(1..=384_000).contains(&out.rate) {
            return Err("在线音频的采样率或通道格式不受支持。");
        }
        Ok(out)
    }
}

#[derive(Default)]
pub(super) struct Progress {
    samples: AtomicU64,
    pub(super) buffering: AtomicBool,
    failure: Mutex<Option<String>>,
}

impl Progress {
    fn fail(&self, error: &str) {
        *self.failure.lock().unwrap() = Some(error.to_owned());
    }
    pub(super) fn error(&self) -> Option<String> {
        self.failure.lock().unwrap().clone()
    }
}

struct Task {
    rx: Receiver<Vec<f32>>,
    cancel: Arc<AtomicBool>,
    progress: Arc<Progress>,
    download: Arc<Download>,
}

impl Drop for Task {
    fn drop(&mut self) {
        self.cancel.store(true, Relaxed);
        self.download.changed.notify_all();
    }
}

fn decoder(
    download: &Arc<Download>,
    cancel: Arc<AtomicBool>,
    hint: &'static str,
) -> Result<Decoder<ReadGrowing>, &'static str> {
    let complete = {
        let state = download.state.lock().unwrap();
        matches!(state.end, Some(End::Complete)).then_some(state.bytes)
    };
    let mut builder = Decoder::builder()
        .with_data(ReadGrowing {
            file: download.open().map_err(|_| "无法读取临时音频。")?,
            download: download.clone(),
            cancelled: cancel,
            position: 0,
        })
        .with_hint(hint);
    if let Some(bytes) = complete {
        builder = builder.with_byte_len(bytes);
    }
    builder.build().map_err(|_| "无法解码在线音频。")
}

type Ready = Receiver<Result<Spec, &'static str>>;

fn start_decoder(
    download: &Arc<Download>,
    hint: &'static str,
    position: Duration,
    known: Option<Spec>,
) -> Result<(Task, Ready), AudioError> {
    let cancel = Arc::new(AtomicBool::new(false));
    let progress = Arc::new(Progress::default());
    progress.buffering.store(true, Relaxed);
    let (tx, rx) = mpsc::sync_channel(PCM_BLOCKS);
    let (ready_tx, ready) = mpsc::channel();
    let task = Task {
        rx,
        cancel: cancel.clone(),
        progress: progress.clone(),
        download: download.clone(),
    };
    let download = download.clone();
    thread::Builder::new()
        .name("kumori-decode".into())
        .spawn(move || {
            let mut ready_sent = false;
            let mut decode = || -> Result<(), &'static str> {
                let mut source = decoder(&download, cancel.clone(), hint)?;
                let mut scan = position;
                if !position.is_zero() && download.complete() {
                    if source.try_seek(position).is_ok() {
                        scan = Duration::ZERO;
                    } else {
                        source = decoder(&download, cancel.clone(), hint)?;
                    }
                }
                let spec = Spec::from_source(&source)?;
                if known.is_some_and(|expected| expected != spec) {
                    return Err("在线音频的格式在播放期间发生变化。");
                }

                // A seek into data that has not arrived scans forward on this
                // worker, never in the UI or audio callback. It is cancellable.
                let frames = (scan.as_nanos() * u128::from(spec.rate) / 1_000_000_000)
                    .min(u128::from(u64::MAX)) as u64;
                let mut remaining = frames.saturating_mul(u64::from(spec.channels));
                while remaining != 0 && !cancel.load(Relaxed) && !download.cancelled() {
                    if source.next().is_none() {
                        return Err("无法跳到该位置，音频数据不足。");
                    }
                    remaining -= 1;
                }

                let channels = usize::from(spec.channels);
                let block = channels * FRAME_BLOCK;
                while !cancel.load(Relaxed) && !download.cancelled() {
                    let mut samples = Vec::with_capacity(block);
                    for _ in 0..block {
                        match source.next() {
                            Some(sample) => samples.push(sample),
                            None => break,
                        }
                    }
                    samples.truncate(samples.len() / channels * channels);
                    let at_end = samples.len() < block;
                    if !samples.is_empty() {
                        if tx.send(samples).is_err() {
                            return Ok(());
                        }
                        if !ready_sent {
                            ready_sent = true;
                            let _ = ready_tx.send(Ok(spec));
                        }
                    }
                    if at_end {
                        if let Some(reason) =
                            download.state.lock().unwrap().end.and_then(End::failure)
                        {
                            return Err(reason);
                        }
                        break;
                    }
                }
                if !ready_sent {
                    return Err("在线音频未提供可播放数据。");
                }
                Ok(())
            };
            if let Err(error) = (decode)() {
                if !cancel.load(Relaxed) && !download.cancelled() {
                    progress.fail(error);
                    if !ready_sent {
                        let _ = ready_tx.send(Err(error));
                    }
                }
            }
        })
        .map_err(|_| AudioError::Other("无法启动在线音频解码。".into()))?;
    Ok((task, ready))
}

pub struct Progressive {
    download: Arc<Download>,
    hint: &'static str,
    spec: Spec,
    initial: Option<Task>,
}

impl Drop for Progressive {
    fn drop(&mut self) {
        self.download.stop.store(true, Relaxed);
        self.download.changed.notify_all();
    }
}

impl Progressive {
    pub(super) fn source(&mut self, position: Duration) -> Result<PcmSource, AudioError> {
        let task = match self.initial.take() {
            Some(task) if position.is_zero() => task,
            _ => start_decoder(&self.download, self.hint, position, Some(self.spec))?.0,
        };
        Ok(PcmSource {
            task,
            spec: self.spec,
            block: Vec::new().into_iter(),
            consumed: 0,
            zero_remaining: 0,
        })
    }
}

pub(super) struct PcmSource {
    task: Task,
    spec: Spec,
    block: std::vec::IntoIter<f32>,
    consumed: u64,
    zero_remaining: u16,
}

impl PcmSource {
    pub(super) fn observer(&self) -> Observer {
        Observer {
            progress: self.task.progress.clone(),
            spec: self.spec,
        }
    }
}

#[derive(Clone)]
pub(super) struct Observer {
    pub(super) progress: Arc<Progress>,
    spec: Spec,
}

impl Observer {
    pub(super) fn position(&self) -> Duration {
        Duration::from_secs_f64(
            self.progress.samples.load(Relaxed) as f64
                / (f64::from(self.spec.channels) * f64::from(self.spec.rate)),
        )
    }
}

impl Iterator for PcmSource {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        if self.zero_remaining != 0 {
            self.zero_remaining -= 1;
            return Some(0.0);
        }
        if self.block.len() == 0 {
            match self.task.rx.try_recv() {
                Ok(block) => {
                    self.block = block.into_iter();
                    self.task.progress.buffering.store(false, Relaxed);
                }
                Err(TryRecvError::Empty) => {
                    // Emit one silent interleaved frame, not end-of-track.
                    // No network, disk I/O, waiting, or locking on the callback.
                    self.task.progress.buffering.store(true, Relaxed);
                    self.zero_remaining = self.spec.channels - 1;
                    return Some(0.0);
                }
                Err(TryRecvError::Disconnected) => return None,
            }
        }
        let sample = self.block.next()?;
        self.consumed += 1;
        self.task.progress.samples.store(self.consumed, Relaxed);
        Some(sample)
    }
}

impl Source for PcmSource {
    fn current_span_len(&self) -> Option<usize> {
        None
    }
    fn channels(&self) -> u16 {
        self.spec.channels
    }
    fn sample_rate(&self) -> u32 {
        self.spec.rate
    }
    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

fn streaming_hint(header: &[u8; 12]) -> Option<&'static str> {
    if header.starts_with(b"fLaC") {
        Some("flac")
    } else if header.starts_with(b"ID3")
        || (header[0] == 0xff
            && header[1] & 0xe0 == 0xe0
            && header[1] & 0x18 != 0x08
            && header[1] & 0x06 != 0
            && header[2] & 0xf0 != 0xf0
            && header[2] & 0x0c != 0x0c)
    {
        Some("mp3")
    } else if header.starts_with(b"RIFF") && &header[8..] == b"WAVE" {
        Some("wav")
    } else if header.starts_with(b"OggS") {
        Some("ogg")
    } else {
        None
    }
}

pub(super) fn prepare(
    response: ureq::Response,
    cancelled: Arc<AtomicBool>,
    allow_streaming: bool,
    cache: Option<CommitCache>,
    connection: Connection,
    progress: Option<Arc<AudioProgress>>,
) -> Result<Prepared, AudioError> {
    let expected = response
        .header("content-encoding")
        .is_none_or(|encoding| encoding.eq_ignore_ascii_case("identity"))
        .then(|| {
            response
                .header("content-length")
                .and_then(|n| n.parse::<u64>().ok())
        })
        .flatten();
    if expected.is_some_and(|n| n > MAX_BYTES) {
        return Err("在线音频超过了 96 MB 的单曲缓存上限。".into());
    }
    let download = Arc::new(Download {
        file: NamedTempFile::new().map_err(|_| "无法创建临时音频文件。")?,
        state: Mutex::new(State::default()),
        changed: Condvar::new(),
        cancelled,
        stop: AtomicBool::new(false),
    });
    let file = download.open()?;
    let writer = download.clone();
    let reader = response.into_reader();
    thread::Builder::new()
        .name("kumori-download".into())
        .spawn(move || {
            writer.write(reader, file, expected, cache, progress);
            drop(connection);
        })
        .map_err(|_| AudioError::Other("无法启动在线音频下载。".into()))?;

    if allow_streaming {
        if download.wait_for(Some(FLAC_START_BYTES))? >= FLAC_START_BYTES && !download.complete() {
            let mut file = download.open()?;
            let mut header = [0; 12];
            if file.read_exact(&mut header).is_ok()
                && let Some(hint) = streaming_hint(&header)
            {
                if hint != "flac" {
                    download.wait_for(Some(START_BYTES))?;
                }
                if !download.complete() {
                    let (task, ready) = start_decoder(&download, hint, Duration::ZERO, None)?;
                    if let Ok(Ok(spec)) = ready.recv() {
                        return Ok(Prepared::Progressive(Progressive {
                            download,
                            hint,
                            spec,
                            initial: Some(task),
                        }));
                    }
                }
                // Some containers need data near the end or use an unsupported
                // codec. Let the original complete-file decoder try once.
            }
        }
    }
    download.wait_for(None)?;
    Ok(Prepared::File(download.open()?, 1.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::BufReader,
        net::{TcpListener, TcpStream},
        sync::mpsc::Sender,
        thread::JoinHandle,
    };

    const RATE: u32 = 8_000;

    fn wave() -> Vec<u8> {
        let data_len = RATE * 8 * 2;
        let mut data = b"RIFF".to_vec();
        data.extend((36 + data_len).to_le_bytes());
        data.extend(b"WAVEfmt ");
        data.extend(16u32.to_le_bytes());
        data.extend(1u16.to_le_bytes()); // PCM
        data.extend(1u16.to_le_bytes()); // Mono
        data.extend(RATE.to_le_bytes());
        data.extend((2 * RATE).to_le_bytes());
        data.extend(2u16.to_le_bytes());
        data.extend(16u16.to_le_bytes());
        data.extend(b"data");
        data.extend(data_len.to_le_bytes());
        for i in 0..RATE * 8 {
            data.extend((if i < RATE * 4 { 1000i16 } else { 12000i16 }).to_le_bytes());
        }
        data
    }

    fn request(socket: &mut TcpStream) {
        socket
            .set_read_timeout(Some(Duration::from_secs(4)))
            .unwrap();
        let mut reader = BufReader::new(socket);
        let mut request = String::new();
        use io::BufRead;
        loop {
            request.clear();
            if reader.read_line(&mut request).unwrap() == 0 || &request == "\r\n" {
                break;
            }
        }
    }

    fn controlled_audio(
        transfer_rest: bool,
    ) -> (ureq::Response, Sender<()>, JoinHandle<()>, Instant) {
        controlled_prefix(wave(), START_BYTES as usize, transfer_rest)
    }

    fn controlled_prefix(
        body: Vec<u8>,
        prefix_bytes: usize,
        transfer_rest: bool,
    ) -> (ureq::Response, Sender<()>, JoinHandle<()>, Instant) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/track.wav", listener.local_addr().unwrap());
        let (release, gate) = mpsc::channel();
        let worker = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            request(&mut socket);
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\n\r\n",
                body.len()
            )
            .unwrap();
            for block in body[..prefix_bytes].chunks(4096) {
                thread::sleep(Duration::from_millis(15));
                socket.write_all(block).unwrap();
            }
            if gate.recv_timeout(Duration::from_secs(5)).is_ok() && transfer_rest {
                let _ = socket.write_all(&body[prefix_bytes..]);
            }
        });

        let start = Instant::now();
        let response = ureq::AgentBuilder::new()
            .timeout_read(Duration::from_secs(6))
            .build()
            .get(&url)
            .call()
            .unwrap();
        (response, release, worker, start)
    }

    fn setup(
        response: ureq::Response,
        cache: Option<CommitCache>,
    ) -> (Progressive, Arc<AtomicBool>) {
        let cancel = Arc::new(AtomicBool::new(false));
        let connection = Connection::acquire(&cancel).unwrap();
        let prepared = prepare(response, cancel.clone(), true, cache, connection, None).unwrap();
        let Prepared::Progressive(input) = prepared else {
            panic!("buffered audio should be playable before the server releases the tail")
        };
        (input, cancel)
    }

    fn until(mut condition: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(4);
        while !condition() {
            assert!(Instant::now() < deadline, "event timed out");
            thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn native_flac_plays_with_less_than_the_regular_startup_buffer() {
        let body = include_bytes!("tests/constant.flac").to_vec();
        assert!(body.len() > START_BYTES as usize);
        let prefix = 8 * 1024;
        let (response, release, server, _) = controlled_prefix(body, prefix, true);
        let (mut input, _) = setup(response, None);
        assert_eq!(input.hint, "flac");
        assert!(input.download.state.lock().unwrap().bytes <= prefix as u64);
        let mut source = input.source(Duration::ZERO).unwrap();
        assert_eq!(source.sample_rate(), 48_000);
        assert!(source.next().unwrap() > 0.05);
        release.send(()).unwrap();
        server.join().unwrap();
    }

    #[test]
    fn slow_http_opens_before_full_download_and_underrun_keeps_sample_time() {
        let (response, release, server, start) = controlled_audio(true);
        let (mut input, _) = setup(response, None);
        let mut source = input.source(Duration::ZERO).unwrap();
        assert!(!input.download.complete());
        let first = source.next().unwrap();
        assert!(first > 0.02);
        let before = start.elapsed();
        let observer = source.observer();
        let mut real_samples = 1;
        until(|| {
            for _ in 0..512 {
                let frame = source.next().expect("a temporary underrun is not EOF");
                if frame > 0.02 {
                    real_samples += 1;
                }
            }
            real_samples > 15_000 && observer.progress.buffering.load(Relaxed)
        });
        let at = observer.position();
        for _ in 0..512 {
            assert_eq!(source.next(), Some(0.0));
        }
        assert_eq!(
            observer.position(),
            at,
            "silent waits must not advance lyrics"
        );
        thread::sleep(before.saturating_add(Duration::from_millis(220)));
        release.send(()).unwrap();
        until(|| input.download.complete());
        let finished = start.elapsed();
        until(|| source.next().is_some_and(|sample| sample > 0.02));
        assert_eq!(observer.progress.error(), None);
        println!(
            "slow HTTP WAV: first decoded PCM {} ms, complete transfer {} ms",
            before.as_millis(),
            finished.as_millis()
        );
        assert!(before + Duration::from_millis(150) < finished);
        server.join().unwrap();
    }

    #[test]
    fn seeking_past_downloaded_audio_returns_without_waiting_and_lands_on_target() {
        let (response, release, server, _) = controlled_audio(true);
        let (mut input, _) = setup(response, None);
        let mut preview = input.source(Duration::from_secs(5)).unwrap();
        // The server is waiting for release, so only the missing-data state
        // can appear before this return. A synchronous seek would deadlock.
        assert_eq!(preview.next(), Some(0.0));
        assert!(preview.observer().progress.buffering.load(Relaxed));
        assert_eq!(preview.observer().position(), Duration::ZERO);
        release.send(()).unwrap();
        until(|| {
            preview.next().is_some_and(|sample| {
                assert!(sample == 0.0 || sample > 0.3, "seek emitted earlier audio");
                sample > 0.3
            })
        });
        server.join().unwrap();
    }

    #[test]
    fn incomplete_http_transfer_stops_with_error_and_does_not_commit_cache() {
        let (response, release, server, _) = controlled_audio(false);
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(&dir.path().join("library.json"), 8);
        let (mut input, _) = setup(
            response,
            Some(CommitCache {
                cache: cache.clone(),
                user: 1,
                song: 2,
                quality: Quality::High,
            }),
        );
        assert!(cache.open(1, 2, Quality::High).is_none());
        let mut source = input.source(Duration::ZERO).unwrap();
        let observer = source.observer();
        release.send(()).unwrap();
        until(|| {
            for _ in 0..1024 {
                if source.next().is_none() {
                    return true;
                }
            }
            false
        });
        assert!(observer.progress.error().is_some());
        assert!(!input.download.complete());
        assert!(cache.open(1, 2, Quality::High).is_none());
        server.join().unwrap();
    }

    #[test]
    fn switching_tracks_cancels_old_worker_even_when_waiting_for_unavailable_bytes() {
        let (response, release, server, _) = controlled_audio(true);
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(&dir.path().join("library.json"), 8);
        let (mut input, cancel) = setup(
            response,
            Some(CommitCache {
                cache: cache.clone(),
                user: 1,
                song: 3,
                quality: Quality::High,
            }),
        );
        let download = input.download.clone();
        let source = input.source(Duration::from_secs(7)).unwrap();
        assert!(source.observer().progress.buffering.load(Relaxed));
        drop(source);
        drop(input);
        assert!(
            !cancel.load(Relaxed),
            "cancelling old active audio must not poison a new request"
        );
        release.send(()).unwrap();
        until(|| download.state.lock().unwrap().end.is_some());
        assert!(!download.complete());
        assert!(cache.open(1, 3, Quality::High).is_none());
        server.join().unwrap();
    }

    #[test]
    fn full_download_cache_appears_atomically_after_completion() {
        let (response, release, server, _) = controlled_audio(true);
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(&dir.path().join("library.json"), 8);
        let (input, _) = setup(
            response,
            Some(CommitCache {
                cache: cache.clone(),
                user: 1,
                song: 4,
                quality: Quality::High,
            }),
        );
        assert!(cache.open(1, 4, Quality::High).is_none());
        release.send(()).unwrap();
        until(|| cache.open(1, 4, Quality::High).is_some());
        assert!(input.download.complete());
        let mut bytes = Vec::new();
        cache
            .open(1, 4, Quality::High)
            .unwrap()
            .read_to_end(&mut bytes)
            .unwrap();
        assert_eq!(bytes, wave());
        server.join().unwrap();
    }
}
