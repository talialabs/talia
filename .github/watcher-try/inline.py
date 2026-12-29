"""The old structure: a job runs on the thread that asks, with a lock held."""
import re
path = "crates/talia-watch/src/lib.rs"
text = open(path).read()
text = text.split("#[cfg(test)]")[0]
a = text.index("pub struct WatchThread<S> {")
b = text.index("/// One watcher, for those")
text = text[:a] + '''pub struct WatchThread<S>(Mutex<S>);
impl<S: Default + 'static> WatchThread<S> {
    pub fn new(_: Arc<dyn Clock>) -> Self { Self(Mutex::new(S::default())) }
    pub async fn ask<T: Send + 'static>(&self, job: impl FnOnce(&mut S) -> notify::Result<T> + Send + 'static) -> notify::Result<T> {
        job(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
    pub fn tell(&self, job: impl FnOnce(&mut S) + Send + 'static) {
        job(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner));
    }
}
''' + text[b:]
open(path, "w").write("#![allow(unused, dead_code)]\n" + text)
