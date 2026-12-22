//! A legacy WGL registration needs a D3D11 copy. Flush alone submits it,
//! so wait for the GPU event off the render thread before allowing a
//! separate device to sample the NT texture. The pool bounds the queue.
use super::*;
use crate::export::{ExportShared, publish};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::sync::mpsc;
use std::thread::JoinHandle;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateEventW(
        attributes: *const c_void,
        manual: Bool32,
        set: Bool32,
        name: *const u16,
    ) -> Handle;
    fn WaitForSingleObject(event: Handle, timeout: u32) -> u32;
}

// d3d11_3.h, ID3D11DeviceContext3. The first 144 entries are inherited.
const CONTEXT3: Guid = Guid {
    data1: 0xb4e3c01d,
    data2: 0xe79e,
    data3: 0x4637,
    data4: [0x91, 0xb2, 0x51, 0x0e, 0x9f, 0x4c, 0x9b, 0x8f],
};

#[repr(C)]
struct Context3Vtbl {
    inherited: [*const c_void; 144],
    flush1: unsafe extern "system" fn(Handle, u32, Handle),
}

struct Context3(Handle);

impl Drop for Context3 {
    fn drop(&mut self) {
        unsafe { com_release(self.0) };
    }
}

pub(super) fn event() -> Option<OwnedHandle> {
    // Auto-reset. The buffer cannot circulate until its one waiter returns.
    let h = unsafe { CreateEventW(std::ptr::null(), 0, 0, std::ptr::null()) };
    (!h.is_null()).then(|| unsafe { OwnedHandle::from_raw_handle(h) })
}

fn completed(buffer: &SurfaceBuffer, shutdown: &AtomicBool) -> bool {
    if !buffer.waiting {
        return true;
    }
    let event = buffer.event.as_ref().expect("submitted GPU event");
    while !shutdown.load(Ordering::Acquire) {
        // Never hold the immediate context while waiting. A finite timeout
        // lets detach collect outstanding buffers even after device loss.
        match unsafe { WaitForSingleObject(event.as_raw_handle(), 25) } {
            0 => return true,
            258 => continue, // WAIT_TIMEOUT
            _ => return false,
        }
    }
    false
}

pub(in crate::export) struct Publisher {
    context: Context3,
    shared: Arc<ExportShared>,
    tx: Option<mpsc::Sender<SurfaceBuffer>>,
    worker: Option<JoinHandle<()>>,
}

impl Publisher {
    pub(in crate::export) fn start(gl: &GlContext, shared: Arc<ExportShared>) -> Option<Self> {
        let context = {
            let ctx = gl.d3d.context.lock();
            let mut ptr = NULL_HANDLE;
            let hr =
                unsafe { (vtbl::<IUnknownVtbl>(*ctx).query_interface)(*ctx, &CONTEXT3, &mut ptr) };
            if hr < 0 || ptr.is_null() {
                return None;
            }
            Context3(ptr)
        };
        let (tx, rx) = mpsc::channel::<SurfaceBuffer>();
        let owner = shared.clone();
        let worker = std::thread::Builder::new()
            .name("mpv-d3d-completion".into())
            .spawn(move || {
                for mut buffer in rx {
                    if !completed(&buffer, &shared.shutdown)
                        || shared.shutdown.load(Ordering::Acquire)
                    {
                        let mut state = shared.state.lock();
                        state.live -= 1;
                        state.retired.push(buffer);
                        shared.buffer_available(true);
                        continue;
                    }
                    buffer.waiting = false;
                    publish(&shared, buffer, &|| {
                        shared.callback_pending.store(true, Ordering::Release);
                        shared.notify();
                    });
                }
            })
            .ok()?;
        Some(Self {
            context,
            shared: owner,
            tx: Some(tx),
            worker: Some(worker),
        })
    }

    pub(in crate::export) fn submit(&self, gl: &GlContext, mut buffer: SurfaceBuffer) {
        {
            let ctx = gl.d3d.context.lock();
            if !buffer.unlock_with_context(gl) {
                drop(ctx);
                self.shared.state.lock().free.push(buffer);
                return;
            }
            // A direct allocation needs only WGL unlock. Keep its notification
            // in FIFO order if a later allocation switches to the copy path.
            if !buffer.interop_texture.is_null()
                && let Some(event) = &buffer.event
            {
                unsafe {
                    (vtbl::<ID3D11DeviceContextVtbl>(*ctx).copy_resource)(
                        *ctx,
                        buffer.texture,
                        buffer.interop_texture,
                    );
                    // D3D11_CONTEXT_TYPE_ALL
                    (vtbl::<Context3Vtbl>(self.context.0).flush1)(
                        self.context.0,
                        0,
                        event.as_raw_handle(),
                    );
                }
                buffer.waiting = true;
                buffer.ready_for_sampling = true;
            } else {
                buffer.flush_export(*ctx);
            }
        }
        if let Err(err) = self.tx.as_ref().unwrap().send(buffer) {
            let mut state = self.shared.state.lock();
            state.live -= 1;
            state.retired.push(err.0);
            self.shared.buffer_available(true);
        }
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
