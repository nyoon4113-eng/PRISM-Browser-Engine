// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Where OpenGL ES comes from: EGL, which makes contexts and knows where
//! the functions are.

use std::cell::Cell;
use std::ffi::{CStr, CString, c_char, c_void};
use std::sync::atomic::{AtomicPtr, Ordering::Relaxed};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

type Ptr = *mut c_void;

macro_rules! functions {
    ($($name:ident $egl:literal ($($t:ty),*) -> $r:ty;)*) => {
        #[derive(Clone, Copy)]
        struct Functions { $($name: unsafe extern "system" fn($($t),*) -> $r),* }
        impl Functions {
            fn load(find: &dyn Fn(&CStr) -> Ptr) -> Option<Functions> {
                Some(Functions { $($name: {
                    let at = find($egl);
                    if at.is_null() {
                        return None;
                    }
                    // SAFETY: EGL says that this is the function's type.
                    unsafe {
                        std::mem::transmute::<Ptr, unsafe extern "system" fn($($t),*) -> $r>(at)
                    }
                }),* })
            }
        }
    };
}

functions! {
    find c"eglGetProcAddress"(*const c_char) -> Ptr;
    display c"eglGetDisplay"(Ptr) -> Ptr;
    initialize c"eglInitialize"(Ptr, *mut i32, *mut i32) -> u32;
    query c"eglQueryString"(Ptr, i32) -> *const c_char;
    bind c"eglBindAPI"(u32) -> u32;
    choose c"eglChooseConfig"(Ptr, *const i32, *mut Ptr, i32, *mut i32) -> u32;
    context c"eglCreateContext"(Ptr, Ptr, Ptr, *const i32) -> Ptr;
    surface c"eglCreatePbufferSurface"(Ptr, Ptr, *const i32) -> Ptr;
    current c"eglMakeCurrent"(Ptr, Ptr, Ptr, Ptr) -> u32;
    drop_context c"eglDestroyContext"(Ptr, Ptr) -> u32;
    drop_surface c"eglDestroySurface"(Ptr, Ptr) -> u32;
}

struct Egl {
    f: Functions,
    display: Ptr,
    /// ANGLE: it checks what pages ask for.
    checks: bool,
    extensions: String,
}

// SAFETY: EGL's functions may be called from any thread, and the display is
// only a name.
unsafe impl Send for Egl {}
// SAFETY: as above.
unsafe impl Sync for Egl {}

const NONE: i32 = 0x3038;

fn text(at: *const c_char) -> String {
    if at.is_null() {
        return String::new();
    }
    // SAFETY: EGL gives text that ends with a zero and stays.
    unsafe { CStr::from_ptr(at) }.to_string_lossy().into_owned()
}

#[cfg(windows)]
fn functions() -> Option<Functions> {
    use mozangle::egl::ffi as e;
    let find = |name: &CStr| -> Ptr {
        let own: Ptr = match name.to_bytes() {
            b"eglGetProcAddress" => e::GetProcAddress as *const () as Ptr,
            b"eglGetDisplay" => e::GetDisplay as *const () as Ptr,
            b"eglInitialize" => e::Initialize as *const () as Ptr,
            b"eglQueryString" => e::QueryString as *const () as Ptr,
            b"eglBindAPI" => e::BindAPI as *const () as Ptr,
            b"eglChooseConfig" => e::ChooseConfig as *const () as Ptr,
            b"eglCreateContext" => e::CreateContext as *const () as Ptr,
            b"eglCreatePbufferSurface" => e::CreatePbufferSurface as *const () as Ptr,
            b"eglMakeCurrent" => e::MakeCurrent as *const () as Ptr,
            b"eglDestroyContext" => e::DestroyContext as *const () as Ptr,
            b"eglDestroySurface" => e::DestroySurface as *const () as Ptr,
            _ => std::ptr::null_mut(),
        };
        own
    };
    Functions::load(&find)
}

#[cfg(not(windows))]
fn functions() -> Option<Functions> {
    // Another one can be tried with, like a build of ANGLE.
    let name = std::env::var("PRISM_EGL").unwrap_or_else(|_| "libEGL.so.1".into());
    // SAFETY: it is the system's own library, or the one its user names.
    let lib = unsafe { libloading::Library::new(name) }.ok()?;
    // It stays as long as the program.
    let lib: &'static libloading::Library = Box::leak(Box::new(lib));
    let find = |name: &CStr| {
        // SAFETY: only its address is taken here.
        let found = unsafe { lib.get::<Ptr>(name.to_bytes_with_nul()) };
        found.map_or(std::ptr::null_mut(), |s| {
            // SAFETY: a symbol is where its function is.
            unsafe { s.try_as_raw_ptr() }.unwrap_or(std::ptr::null_mut())
        })
    };
    Functions::load(&find)
}

/// All contexts draw through one Direct3D device.
const ONE_DEVICE: bool = cfg!(windows);

/// One thread's turn to use OpenGL ES, until it is dropped.
pub struct Turn {
    held: Option<MutexGuard<'static, ()>>,
}

/// Waits for this thread's turn. On Windows all contexts draw through one
/// Direct3D device, which only one thread at a time may use, and ANGLE leaves
/// that to its user. Elsewhere every thread may draw at once.
pub fn turn() -> Turn {
    static ONE: Mutex<()> = Mutex::new(());
    // A thread that has its turn already goes on with it.
    let wait = ONE_DEVICE && !MINE.replace(ONE_DEVICE);
    let held = wait.then(|| ONE.lock().unwrap_or_else(PoisonError::into_inner));
    Turn { held }
}

impl Drop for Turn {
    fn drop(&mut self) {
        if self.held.is_some() {
            MINE.set(false);
        }
    }
}

/// The context that drew last, for whoever has the turn.
static LAST: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());

thread_local! {
    static MINE: Cell<bool> = const { Cell::new(false) };
}

fn egl() -> Option<&'static Egl> {
    static EGL: OnceLock<Option<Egl>> = OnceLock::new();
    let made = || {
        let f = functions()?;
        // SAFETY: the calls are made as EGL's own description says.
        unsafe {
            let display = platform(&f).unwrap_or_else(|| (f.display)(std::ptr::null_mut()));
            if display.is_null()
                || (f.initialize)(display, &mut 0, &mut 0) == 0
                || (f.bind)(0x30A0) == 0
            {
                return None;
            }
            let extensions = text((f.query)(display, 0x3055));
            Some(Egl {
                f,
                display,
                checks: extensions.contains("EGL_ANGLE_create_context_webgl_compatibility"),
                extensions,
            })
        }
    };
    EGL.get_or_init(made).as_ref()
}

/// A display that needs no window, where the system has a kind for that.
#[cfg(not(windows))]
unsafe fn platform(f: &Functions) -> Option<Ptr> {
    // SAFETY: with no display it names what there is before one.
    let there = text(unsafe { (f.query)(std::ptr::null_mut(), 0x3055) });
    let name = c"eglGetPlatformDisplayEXT";
    // SAFETY: the name ends with a zero.
    let at = unsafe { (f.find)(name.as_ptr()) };
    let (kind, options): (u32, &[i32]) = if there.contains("EGL_ANGLE_platform_angle_vulkan") {
        (0x3202, &[0x3203, 0x3450, 0x3209, 0x3487, NONE])
    } else if there.contains("EGL_MESA_platform_surfaceless") {
        (0x31DD, &[NONE])
    } else {
        return None;
    };
    if at.is_null() {
        return None;
    }
    type Get = unsafe extern "system" fn(u32, Ptr, *const i32) -> Ptr;
    // SAFETY: that is the type of this function, and the options end.
    let made = unsafe {
        std::mem::transmute::<Ptr, Get>(at)(kind, std::ptr::null_mut(), options.as_ptr())
    };
    (!made.is_null()).then_some(made)
}

#[cfg(windows)]
unsafe fn platform(_: &Functions) -> Option<Ptr> {
    None
}

thread_local! {
    /// The context whose calls this thread makes.
    static CURRENT: Cell<Ptr> = const { Cell::new(std::ptr::null_mut()) };
}

/// A context with nothing to show.
pub(crate) struct Context {
    egl: &'static Egl,
    context: Ptr,
    surface: Ptr,
}

impl Context {
    pub fn new(two: bool) -> Option<Context> {
        let _turn = turn();
        let egl = egl()?;
        let (f, display) = (&egl.f, egl.display);
        let kind = if two { 0x40 } else { 4 };
        let wants = [
            0x3033, 1, 0x3040, kind, 0x3024, 8, 0x3023, 8, 0x3022, 8, NONE,
        ];
        let mut options = vec![0x3098, if two { 3 } else { 2 }];
        let there = |name: &str| egl.extensions.split(' ').any(|e| e == name);
        if egl.checks {
            options.extend([0x33AC, 1]);
            for (name, option) in [
                ("EGL_ANGLE_robust_resource_initialization", [0x3453, 1]),
                (
                    "EGL_CHROMIUM_create_context_bind_generates_resource",
                    [0x33AD, 0],
                ),
                ("EGL_ANGLE_create_context_client_arrays", [0x3452, 0]),
                ("EGL_ANGLE_create_context_extensions_enabled", [0x345F, 0]),
            ] {
                if there(name) {
                    options.extend(option);
                }
            }
        }
        if there("EGL_EXT_create_context_robustness") {
            options.extend([0x30BF, 1]);
        }
        options.push(NONE);
        let mut config = std::ptr::null_mut();
        let mut count = 0;
        // SAFETY: the lists end, and there is room for one config.
        unsafe {
            (f.bind)(0x30A0);
            if (f.choose)(display, wants.as_ptr(), &mut config, 1, &mut count) == 0 || count == 0 {
                return None;
            }
            let none = std::ptr::null_mut();
            let context = (f.context)(display, config, none, options.as_ptr());
            if context.is_null() {
                return None;
            }
            let size = [0x3057, 1, 0x3056, 1, NONE];
            let surface = (f.surface)(display, config, size.as_ptr());
            let made = Context {
                egl,
                context,
                surface,
            };
            made.make_current().then_some(made)
        }
    }

    pub fn checks(&self) -> bool {
        self.egl.checks
    }

    /// From here on this thread's calls are for this context.
    pub fn make_current(&self) -> bool {
        CURRENT.with(|c| {
            // On the one device, what another context did is not what this
            // one knows of, until it becomes current once more.
            let other = ONE_DEVICE && LAST.swap(self.context, Relaxed) != self.context;
            if c.get() == self.context && !other {
                return true;
            }
            let (f, s) = (&self.egl.f, self.surface);
            if other && !c.get().is_null() {
                let none = std::ptr::null_mut();
                // SAFETY: a thread may always let go of its context.
                unsafe { (f.current)(self.egl.display, none, none, none) };
                c.set(none);
            }
            // SAFETY: they were made together, and are used by one thread.
            let went = unsafe { (f.current)(self.egl.display, s, s, self.context) } != 0;
            if went {
                c.set(self.context);
            }
            went
        })
    }

    pub fn find(&self, name: &str) -> Ptr {
        let Ok(name) = CString::new(name) else {
            return std::ptr::null_mut();
        };
        // SAFETY: the name ends with a zero.
        unsafe { (self.egl.f.find)(name.as_ptr()) }
    }
}

impl Drop for Context {
    fn drop(&mut self) {
        let _turn = turn();
        let (f, display, none) = (&self.egl.f, self.egl.display, std::ptr::null_mut());
        // SAFETY: nobody else has them.
        unsafe {
            CURRENT.with(|c| {
                if c.get() == self.context {
                    (f.current)(display, none, none, none);
                    c.set(none);
                }
            });
            LAST.store(none, Relaxed);
            (f.drop_context)(display, self.context);
            if !self.surface.is_null() {
                (f.drop_surface)(display, self.surface);
            }
        }
    }
}
