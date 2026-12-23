//! The daemon's writes, on a thread of their own and one after the other, so the core never waits for the disk and
//! nothing older ever lands on something newer.

pub(crate) struct Disk(flume::Sender<Box<dyn FnOnce() + Send>>);

impl Disk {
    pub fn start() -> Self {
        let (send, writes) = flume::unbounded::<Box<dyn FnOnce() + Send>>();
        std::thread::spawn(move || writes.iter().for_each(|write| write()));
        Self(send)
    }

    pub fn run(&self, write: impl FnOnce() + Send + 'static) {
        let _ = self.0.send(Box::new(write));
    }

    /// Waits until everything given so far is written, before the daemon ends or becomes another one.
    pub fn flush(&self) {
        let (written, all) = flume::bounded::<()>(0);
        self.run(move || drop(written));
        let _ = all.recv();
    }
}
