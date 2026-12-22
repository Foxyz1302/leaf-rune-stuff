//! Export a sync_file after rendering. Wait for it off the render thread
//! before exposing the buffer, including to explicit-sync Vulkan importers.
//! The pool bounds queued frames and one FIFO preserves presentation order.
use super::Error;
use super::{EGLDisplay, GlContext, SurfaceBuffer, display_has_extension, gl_proc_address};
use crate::export::{ExportBackend, ExportShared, publish};
use std::ffi::{c_int, c_void};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::thread::JoinHandle;

type Sync = *mut c_void;
struct Fns {
    create: unsafe extern "C" fn(EGLDisplay, u32, *const c_int) -> Sync,
    destroy: unsafe extern "C" fn(EGLDisplay, Sync) -> u32,
    duplicate: unsafe extern "C" fn(EGLDisplay, Sync) -> c_int,
    flush: unsafe extern "C" fn(),
}

impl Fns {
    fn load() -> super::Result<Self> {
        Ok(Self {
            create: load_fn!(
                "eglCreateSyncKHR" as unsafe extern "C" fn(EGLDisplay, u32, *const c_int) -> Sync
            ),
            destroy: load_fn!("eglDestroySyncKHR" as unsafe extern "C" fn(EGLDisplay, Sync) -> u32),
            duplicate: load_fn!(
                "eglDupNativeFenceFDANDROID" as unsafe extern "C" fn(EGLDisplay, Sync) -> c_int
            ),
            flush: load_fn!("glFlush" as unsafe extern "C" fn()),
        })
    }

    fn export(&self, display: EGLDisplay) -> Option<OwnedFd> {
        // SAFETY: the producing context is current here. No attributes
        // requests a new native fence. Flush materializes its sync_file.
        unsafe {
            let sync = (self.create)(
                display,
                0x3144, /* EGL_SYNC_NATIVE_FENCE_ANDROID */
                std::ptr::null(),
            );
            if sync.is_null() {
                return None;
            }
            (self.flush)();
            let fd = (self.duplicate)(display, sync);
            (self.destroy)(display, sync);
            // EGL transfers ownership of the duplicate to the caller.
            (fd >= 0).then(|| OwnedFd::from_raw_fd(fd))
        }
    }
}

fn signalled(fd: &OwnedFd, shutdown: &AtomicBool) -> bool {
    let mut p = libc::pollfd {
        fd: fd.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    for _ in 0..50 {
        if shutdown.load(Ordering::Acquire) {
            break;
        }
        // SAFETY: p describes one live fd held until poll returns.
        let n = unsafe { libc::poll(&mut p, 1, 20) };
        if n > 0 {
            return p.revents == libc::POLLIN;
        }
        if n < 0 && std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
            break;
        }
    }
    false
}

pub(in crate::export) struct Publisher {
    fns: Fns,
    tx: Option<mpsc::Sender<(Option<OwnedFd>, SurfaceBuffer)>>,
    worker: Option<JoinHandle<()>>,
    disabled: Arc<AtomicBool>,
}

impl Publisher {
    pub(in crate::export) fn start(
        gl: &GlContext,
        shared: Arc<ExportShared>,
    ) -> Option<Self> {
        if !display_has_extension(gl.display.0, "EGL_ANDROID_native_fence_sync") {
            return None;
        }
        let fns = Fns::load().ok()?;
        let (tx, rx) = mpsc::channel::<(Option<OwnedFd>, SurfaceBuffer)>();
        let disabled = Arc::new(AtomicBool::new(false));
        let failed = disabled.clone();
        let worker = std::thread::Builder::new()
            .name("mpv-fence".into())
            .spawn(move || {
                for (fd, buffer) in rx {
                    if fd
                        .as_ref()
                        .is_some_and(|fd| !signalled(fd, &shared.shutdown))
                        || shared.shutdown.load(Ordering::Acquire)
                    {
                        // Never expose an unverified frame. Only the render
                        // thread may delete its GL resources. Re-render using
                        // the synchronous fallback even when paused.
                        failed.store(true, Ordering::Release);
                        let mut state = shared.state.lock();
                        state.live -= 1;
                        state.retired.push(buffer);
                        shared.force_render.store(true, Ordering::SeqCst);
                        shared.buffer_available(true);
                    } else {
                        publish(&shared, buffer, &|| {
                            shared.callback_pending.store(true, Ordering::Release);
                            shared.notify();
                        });
                    }
                }
            })
            .ok()?;
        Some(Self {
            fns,
            tx: Some(tx),
            worker: Some(worker),
            disabled,
        })
    }

    pub(in crate::export) fn submit(&self, gl: &GlContext, buffer: SurfaceBuffer) {
        let fd = if self.disabled.load(Ordering::Acquire) {
            None
        } else {
            self.fns.export(gl.display.0)
        };
        if fd.is_none() {
            self.disabled.store(true, Ordering::Release);
            gl.publish_barrier(&buffer);
        }
        // Send completed fallbacks in order behind older pending frames.
        let _ = self.tx.as_ref().unwrap().send((fd, buffer));
    }
}

impl Drop for Publisher {
    fn drop(&mut self) {
        self.tx.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_fence_signals_on_a_supported_context() {
        let Ok(gl) = GlContext::new() else {
            eprintln!("skipping native fence: no render node");
            return;
        };
        gl.make_current().unwrap();
        if !display_has_extension(gl.display.0, "EGL_ANDROID_native_fence_sync") {
            eprintln!("skipping native fence: extension unavailable");
            return;
        }
        let fns = Fns::load().unwrap();
        let fd = fns.export(gl.display.0).unwrap();
        assert!(signalled(&fd, &AtomicBool::new(false)));
        assert!(!signalled(&fd, &AtomicBool::new(true)));
    }

    #[test]
    fn disconnected_wait_does_not_publish() {
        let (read, write) = std::os::unix::net::UnixStream::pair().unwrap();
        drop(write);
        assert!(!signalled(&read.into(), &AtomicBool::new(false)));
    }
}
