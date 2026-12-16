//! `wasi_snapshot_preview1` filesystem implemented in Rust over the VFS.
//!
//! The statically linked CRuby (built against full wasi-libc by ruby.wasm)
//! expects a real filesystem during `ruby_init` — most critically
//! `Init_encodings` loads `enc/encdb` and `Init_prelude` resolves stdlib
//! files through the normal `require` path. Defining these libc symbols in
//! Rust (`--wrap`) serves every guest file read from the embedded `.rodata`
//! VFS, with no JS filesystem shim:
//!
//!  - Preopen directory fd 3 is `/` (the VFS root).
//!  - Guest paths under the compile-time exec prefix
//!    (`/usr/local/lib/ruby/...`) map to `/stdlib/...`.
//!  - Everything else resolves against the VFS directly
//!    (`/app/...`, `/gems/...`, `/stdlib/...`).
//!  - The VFS is read-only: mutating operations return `EROFS`.
//!
//! During `wizer.initialize`, `in_wizer_init()` is true: stdio, clock, and
//! deterministic PRNG run without calling JS-only `env.host_*` imports.
//! At runtime in V8, stdout/stderr delegate to `host_fd_write`, wall-clock
//! time delegates to `host_time_ns`, and entropy delegates to
//! `host_random_bytes` (Contract Lock v2).

#![cfg(target_arch = "wasm32")]

use crate::asyncify;
use crate::vfs;
use std::ffi::{c_int, c_void};
use std::ptr;

extern "C" {
    fn host_fd_write(fd: c_int, ptr: *const u8, len: usize) -> c_int;
    fn host_time_ns() -> u64;
    fn host_proc_exit(code: c_int) -> !;
    fn host_random_bytes(out_ptr: *mut u8, len: usize) -> c_int;

    #[link_name = "__real___wasi_fd_write"]
    fn real_wasi_fd_write(fd: u32, iovs: *const u8, iovs_len: usize, nwritten: *mut u32) -> u16;
    #[link_name = "__real___wasi_proc_exit"]
    fn real_wasi_proc_exit(code: u32) -> !;
}

// WASI errno values (wasi_snapshot_preview1).
const E_SUCCESS: u16 = 0;
const E_BADF: u16 = 8;
const E_INVAL: u16 = 28;
const E_ISDIR: u16 = 31;
const E_NOENT: u16 = 44;
const E_NOSYS: u16 = 52;
const E_NOTDIR: u16 = 54;
const E_NOTSUP: u16 = 58;
const E_ROFS: u16 = 69;
const E_SPIPE: u16 = 70;

const DEFAULT_ENV: &[&str] = &[
    "RAILS_ENV=production",
    "RACK_ENV=production",
    "RUBYOPT=",
    "HOME=/app",
    "TMPDIR=/tmp",
];

#[derive(Clone)]
enum FdEntry {
    Stdin,
    Stdout,
    Stderr,
    Dir { path: String },
    File { path: String, pos: usize },
}

static mut FDS: Option<Vec<Option<FdEntry>>> = None;

fn fds() -> &'static mut Vec<Option<FdEntry>> {
    unsafe {
        if (*ptr::addr_of!(FDS)).is_none() {
            FDS = Some(vec![
                Some(FdEntry::Stdin),
                Some(FdEntry::Stdout),
                Some(FdEntry::Stderr),
                Some(FdEntry::Dir { path: "/".to_string() }),
            ]);
        }
        (*ptr::addr_of_mut!(FDS)).as_mut().unwrap()
    }
}

fn alloc_fd(entry: FdEntry) -> u32 {
    let table = fds();
    for (i, slot) in table.iter_mut().enumerate() {
        if slot.is_none() {
            *slot = Some(entry);
            return i as u32;
        }
    }
    table.push(Some(entry));
    (table.len() - 1) as u32
}

unsafe fn guest_slice<'a>(ptr_in: *const u8, len: usize) -> &'a [u8] {
    if ptr_in.is_null() || len == 0 {
        &[]
    } else {
        std::slice::from_raw_parts(ptr_in, len)
    }
}

unsafe fn guest_slice_mut<'a>(ptr_in: *mut u8, len: usize) -> &'a mut [u8] {
    if ptr_in.is_null() || len == 0 {
        &mut []
    } else {
        std::slice::from_raw_parts_mut(ptr_in, len)
    }
}

unsafe fn write_u32(ptr_in: *mut u8, value: u32) {
    if !ptr_in.is_null() {
        ptr_in.cast::<u32>().write_unaligned(value);
    }
}

unsafe fn write_u64(ptr_in: *mut u8, value: u64) {
    if !ptr_in.is_null() {
        ptr_in.cast::<u64>().write_unaligned(value);
    }
}

unsafe fn read_iovec(iovs: *const u8, index: usize) -> (*const u8, usize) {
    let base = iovs.add(index * 8);
    let buf = base.cast::<u32>().read_unaligned() as *const u8;
    let len = base.add(4).cast::<u32>().read_unaligned() as usize;
    (buf, len)
}

/// Map a guest path (relative to `dir_fd`, or absolute) to a VFS path.
fn resolve_guest_path(dir_fd: u32, raw: &str) -> String {
    let joined = if raw.starts_with('/') {
        raw.to_string()
    } else {
        let base = match fds().get(dir_fd as usize).and_then(|e| e.as_ref()) {
            Some(FdEntry::Dir { path }) => path.clone(),
            _ => "/".to_string(),
        };
        if base == "/" {
            format!("/{}", raw)
        } else {
            format!("{}/{}", base, raw)
        }
    };
    let normalized = vfs::normalize_path(&joined);
    if let Some(rest) = normalized.strip_prefix("/usr/local/lib/ruby/") {
        let candidate = format!("/stdlib/{}", rest);
        if vfs::file_exists(&candidate) || vfs::dir_exists(&candidate) {
            return candidate;
        }
        // Fallback when stdlib was flattened directly into /stdlib without version subdir
        if let Some(after_ver) = rest.split_once('/').map(|(_, tail)| tail) {
            let flat = format!("/stdlib/{}", after_ver);
            if vfs::file_exists(&flat) || vfs::dir_exists(&flat) {
                return flat;
            }
        }
        candidate
    } else if normalized == "/usr/local/lib/ruby" {
        "/stdlib".to_string()
    } else {
        normalized
    }
}

fn path_bytes(ptr_in: *const u8, len: usize) -> String {
    let bytes = unsafe { guest_slice(ptr_in, len) };
    String::from_utf8_lossy(bytes).into_owned()
}

fn cstr_len(ptr_in: *const u8) -> usize {
    if ptr_in.is_null() {
        return 0;
    }
    let mut len = 0usize;
    while len < 4096 {
        let byte = unsafe { ptr_in.add(len).read() };
        if byte == 0 {
            break;
        }
        len += 1;
    }
    len
}

fn path_cstr(ptr_in: *const u8) -> String {
    path_bytes(ptr_in, cstr_len(ptr_in))
}

unsafe fn write_filestat(out: *mut u8, vfs_path: &str, is_dir: bool, size: u64) {
    let buf = guest_slice_mut(out, 64);
    buf.fill(0);
    write_u64(out, 1); // st_dev
    let ino: u64 = vfs_path
        .bytes()
        .fold(1u64, |acc, b| acc.wrapping_mul(31).wrapping_add(b as u64));
    write_u64(out.add(8), ino); // st_ino
    buf[16] = if is_dir { 3 } else { 4 }; // directory / regular_file
    write_u64(out.add(24), 1); // st_nlink
    write_u64(out.add(32), size); // st_size
}

unsafe fn read_into_iovecs(data: &[u8], iovs: *const u8, iovs_len: usize) -> usize {
    let mut written = 0usize;
    for i in 0..iovs_len {
        if written >= data.len() {
            break;
        }
        let (buf, len) = read_iovec(iovs, i);
        if buf.is_null() || len == 0 {
            continue;
        }
        let n = len.min(data.len() - written);
        let dst = guest_slice_mut(buf as *mut u8, n);
        dst.copy_from_slice(&data[written..written + n]);
        written += n;
    }
    written
}

// ---------------------------------------------------------------------------
// Preopen discovery
// ---------------------------------------------------------------------------

#[export_name = "__wrap___wasi_fd_prestat_get"]
pub extern "C" fn fd_prestat_get(fd: u32, result_ptr: *mut u8) -> u16 {
    if fd != 3 {
        return E_BADF;
    }
    unsafe {
        let buf = guest_slice_mut(result_ptr, 8);
        buf.fill(0);
        buf[0] = 0; // directory
        write_u32(result_ptr.add(4), 1);
    }
    E_SUCCESS
}

#[export_name = "__wrap___wasi_fd_prestat_dir_name"]
pub extern "C" fn fd_prestat_dir_name(fd: u32, path_ptr: *mut u8, path_len: usize) -> u16 {
    if fd != 3 {
        return E_BADF;
    }
    unsafe {
        let buf = guest_slice_mut(path_ptr, path_len.min(1));
        if !buf.is_empty() {
            buf[0] = b'/';
        }
    }
    E_SUCCESS
}

// ---------------------------------------------------------------------------
// Open / read / write / seek
// ---------------------------------------------------------------------------

#[export_name = "__wrap___wasi_path_open"]
pub extern "C" fn path_open(
    dir_fd: u32,
    _dir_flags: u32,
    path_ptr: *const u8,
    oflags: u32,
    _rights_base: u64,
    _rights_inh: u64,
    _fd_flags: u32,
    result_fd_ptr: *mut u32,
) -> u16 {
    const OFLAG_CREAT: u32 = 1;
    const OFLAG_DIRECTORY: u32 = 2;
    let raw = path_cstr(path_ptr);
    if raw.is_empty() {
        return E_NOENT;
    }
    let vfs_path = resolve_guest_path(dir_fd, &raw);
    let is_file = vfs::file_exists(&vfs_path);
    let is_dir = vfs::dir_exists(&vfs_path);
    if !is_file && !is_dir {
        return if oflags & OFLAG_CREAT != 0 {
            E_ROFS
        } else {
            E_NOENT
        };
    }
    if oflags & OFLAG_DIRECTORY != 0 && !is_dir {
        return E_NOTDIR;
    }
    let entry = if is_dir && !is_file {
        FdEntry::Dir { path: vfs_path }
    } else {
        FdEntry::File {
            path: vfs_path,
            pos: 0,
        }
    };
    let fd = alloc_fd(entry);
    unsafe { write_u32(result_fd_ptr as *mut u8, fd) };
    E_SUCCESS
}

#[export_name = "__wrap___wasi_fd_read"]
pub extern "C" fn fd_read(
    fd: u32,
    iovs: *const u8,
    iovs_len: usize,
    nread_ptr: *mut u32,
) -> u16 {
    let data = {
        let table = fds();
        match table.get_mut(fd as usize).and_then(|e| e.as_mut()) {
            Some(FdEntry::Stdin) => Vec::new(),
            Some(FdEntry::File { path, pos }) => {
                let bytes = vfs::read_file(path).unwrap_or(&[]);
                let start = (*pos).min(bytes.len());
                bytes[start..].to_vec()
            }
            Some(FdEntry::Dir { .. }) => return E_ISDIR,
            Some(_) => Vec::new(),
            None => return E_BADF,
        }
    };
    let total = unsafe { read_into_iovecs(&data, iovs, iovs_len) };
    if let Some(FdEntry::File { pos, .. }) = fds().get_mut(fd as usize).and_then(|e| e.as_mut()) {
        *pos += total;
    }
    unsafe { write_u32(nread_ptr as *mut u8, total as u32) };
    E_SUCCESS
}

#[export_name = "__wrap___wasi_fd_pread"]
pub extern "C" fn fd_pread(
    fd: u32,
    iovs: *const u8,
    iovs_len: usize,
    offset: u64,
    nread_ptr: *mut u32,
) -> u16 {
    let data = {
        let table = fds();
        match table.get(fd as usize).and_then(|e| e.as_ref()) {
            Some(FdEntry::File { path, .. }) => {
                let bytes = vfs::read_file(path).unwrap_or(&[]);
                let start = (offset as usize).min(bytes.len());
                bytes[start..].to_vec()
            }
            Some(FdEntry::Dir { .. }) => return E_ISDIR,
            Some(_) => Vec::new(),
            None => return E_BADF,
        }
    };
    let total = unsafe { read_into_iovecs(&data, iovs, iovs_len) };
    unsafe { write_u32(nread_ptr as *mut u8, total as u32) };
    E_SUCCESS
}

#[export_name = "__wrap___wasi_fd_write"]
pub extern "C" fn fd_write(
    fd: u32,
    iovs: *const u8,
    iovs_len: usize,
    nwritten_ptr: *mut u32,
) -> u16 {
    match fds().get(fd as usize).and_then(|e| e.as_ref()) {
        Some(FdEntry::Stdout) | Some(FdEntry::Stderr) | Some(FdEntry::Stdin) => {}
        Some(FdEntry::File { .. }) => return E_ROFS,
        Some(FdEntry::Dir { .. }) => return E_ISDIR,
        None => return E_BADF,
    }
    if asyncify::in_wizer_init() {
        let mut nwritten: u32 = 0;
        let status = unsafe { real_wasi_fd_write(fd, iovs, iovs_len, &mut nwritten) };
        unsafe { write_u32(nwritten_ptr as *mut u8, nwritten) };
        return status;
    }
    let mut total = 0usize;
    for i in 0..iovs_len {
        let (buf, len) = unsafe { read_iovec(iovs, i) };
        if buf.is_null() || len == 0 {
            continue;
        }
        let status = unsafe { host_fd_write(fd as c_int, buf, len) };
        if status != 0 {
            return E_NOSYS;
        }
        total += len;
    }
    unsafe { write_u32(nwritten_ptr as *mut u8, total as u32) };
    E_SUCCESS
}

#[export_name = "__wrap___wasi_fd_pwrite"]
pub extern "C" fn fd_pwrite(
    _fd: u32,
    _iovs: *const u8,
    _iovs_len: usize,
    _offset: u64,
    _nwritten_ptr: *mut u32,
) -> u16 {
    E_ROFS
}

#[export_name = "__wrap___wasi_fd_seek"]
pub extern "C" fn fd_seek(fd: u32, offset: i64, whence: u32, result_ptr: *mut u64) -> u16 {
    let end = {
        let table = fds();
        match table.get_mut(fd as usize).and_then(|e| e.as_mut()) {
            Some(FdEntry::File { path, pos }) => {
                let len = vfs::read_file(path).map(|b| b.len() as i64).unwrap_or(0);
                let base = match whence {
                    0 => 0,
                    1 => *pos as i64,
                    2 => len,
                    _ => return E_INVAL,
                };
                let new_pos = base.saturating_add(offset).max(0) as usize;
                *pos = new_pos;
                new_pos as u64
            }
            Some(FdEntry::Dir { .. }) | Some(_) => return E_SPIPE,
            None => return E_BADF,
        }
    };
    unsafe { write_u64(result_ptr as *mut u8, end) };
    E_SUCCESS
}

#[export_name = "__wrap___wasi_fd_tell"]
pub extern "C" fn fd_tell(fd: u32, result_ptr: *mut u64) -> u16 {
    fd_seek(fd, 0, 1, result_ptr)
}

#[export_name = "__wrap___wasi_fd_close"]
pub extern "C" fn fd_close(fd: u32) -> u16 {
    let table = fds();
    match table.get_mut(fd as usize) {
        Some(slot) => {
            *slot = None;
            E_SUCCESS
        }
        None => E_BADF,
    }
}

// ---------------------------------------------------------------------------
// Stat / directory listing
// ---------------------------------------------------------------------------

#[export_name = "__wrap___wasi_fd_fdstat_get"]
pub extern "C" fn fd_fdstat_get(fd: u32, result_ptr: *mut u8) -> u16 {
    let filetype = match fds().get(fd as usize).and_then(|e| e.as_ref()) {
        Some(FdEntry::Stdin) | Some(FdEntry::Stdout) | Some(FdEntry::Stderr) => 2,
        Some(FdEntry::Dir { .. }) => 3,
        Some(FdEntry::File { .. }) => 4,
        None => return E_BADF,
    };
    unsafe {
        let buf = guest_slice_mut(result_ptr, 24);
        buf.fill(0);
        buf[0] = filetype;
        write_u64(result_ptr.add(8), u64::MAX);
        write_u64(result_ptr.add(16), u64::MAX);
    }
    E_SUCCESS
}

#[export_name = "__wrap___wasi_fd_filestat_get"]
pub extern "C" fn fd_filestat_get(fd: u32, result_ptr: *mut u8) -> u16 {
    let (path, is_dir, size) = match fds().get(fd as usize).and_then(|e| e.as_ref()) {
        Some(FdEntry::File { path, .. }) => {
            let size = vfs::read_file(path).map(|b| b.len() as u64).unwrap_or(0);
            (path.clone(), false, size)
        }
        Some(FdEntry::Dir { path }) => (path.clone(), true, 0),
        Some(FdEntry::Stdin) => ("<stdin>".to_string(), false, 0),
        Some(FdEntry::Stdout) => ("<stdout>".to_string(), false, 0),
        Some(FdEntry::Stderr) => ("<stderr>".to_string(), false, 0),
        None => return E_BADF,
    };
    unsafe { write_filestat(result_ptr, &path, is_dir, size) };
    E_SUCCESS
}

#[export_name = "__wrap___wasi_path_filestat_get"]
pub extern "C" fn path_filestat_get(
    dir_fd: u32,
    _lookup_flags: u32,
    path_ptr: *const u8,
    result_ptr: *mut u8,
) -> u16 {
    let raw = path_cstr(path_ptr);
    let vfs_path = resolve_guest_path(dir_fd, &raw);
    if let Some(bytes) = vfs::read_file(&vfs_path) {
        unsafe { write_filestat(result_ptr, &vfs_path, false, bytes.len() as u64) };
        E_SUCCESS
    } else if vfs::dir_exists(&vfs_path) {
        unsafe { write_filestat(result_ptr, &vfs_path, true, 0) };
        E_SUCCESS
    } else {
        E_NOENT
    }
}

#[export_name = "__wrap___wasi_fd_readdir"]
pub extern "C" fn fd_readdir(
    fd: u32,
    buf_ptr: *mut u8,
    buf_len: usize,
    cookie: u64,
    nread_ptr: *mut u32,
) -> u16 {
    let dir_path = match fds().get(fd as usize).and_then(|e| e.as_ref()) {
        Some(FdEntry::Dir { path }) => path.clone(),
        Some(_) => return E_NOTDIR,
        None => return E_BADF,
    };
    let names = vfs::entries(&dir_path);
    let mut written = 0usize;
    let start = cookie as usize;
    for (index, name) in names.iter().enumerate().skip(start) {
        let child = if dir_path == "/" {
            format!("/{}", name)
        } else {
            format!("{}/{}", dir_path, name)
        };
        let is_dir = vfs::dir_exists(&child) && !vfs::file_exists(&child);
        let record_len = 24 + name.len();
        if written + record_len > buf_len {
            break;
        }
        unsafe {
            let out = buf_ptr.add(written);
            write_u64(out, (index + 1) as u64);
            write_u64(out.add(8), (index + 1) as u64);
            write_u32(out.add(16), name.len() as u32);
            *out.add(20) = if is_dir { 3 } else { 4 };
            let dst = guest_slice_mut(out.add(24), name.len());
            dst.copy_from_slice(name.as_bytes());
        }
        written += record_len;
    }
    unsafe { write_u32(nread_ptr as *mut u8, written as u32) };
    E_SUCCESS
}

// ---------------------------------------------------------------------------
// Args / environ / clock / random / misc
// ---------------------------------------------------------------------------

#[export_name = "__wrap___wasi_args_sizes_get"]
pub extern "C" fn args_sizes_get(argc_ptr: *mut u32, argv_buf_size_ptr: *mut u32) -> u16 {
    unsafe {
        write_u32(argc_ptr as *mut u8, 0);
        write_u32(argv_buf_size_ptr as *mut u8, 0);
    }
    E_SUCCESS
}

#[export_name = "__wrap___wasi_args_get"]
pub extern "C" fn args_get(_argv: *mut u8, _argv_buf: *mut u8) -> u16 {
    E_SUCCESS
}

#[export_name = "__wrap___wasi_environ_sizes_get"]
pub extern "C" fn environ_sizes_get(count_ptr: *mut u32, buf_size_ptr: *mut u32) -> u16 {
    let total_bytes: usize = DEFAULT_ENV.iter().map(|s| s.len() + 1).sum();
    unsafe {
        write_u32(count_ptr as *mut u8, DEFAULT_ENV.len() as u32);
        write_u32(buf_size_ptr as *mut u8, total_bytes as u32);
    }
    E_SUCCESS
}

#[export_name = "__wrap___wasi_environ_get"]
pub extern "C" fn environ_get(environ: *mut u8, environ_buf: *mut u8) -> u16 {
    unsafe {
        let mut offset = 0usize;
        for (idx, item) in DEFAULT_ENV.iter().enumerate() {
            let entry_ptr = environ_buf.add(offset);
            let b = item.as_bytes();
            ptr::copy_nonoverlapping(b.as_ptr(), entry_ptr, b.len());
            *entry_ptr.add(b.len()) = 0;
            write_u32(environ.add(idx * 4), entry_ptr as u32);
            offset += b.len() + 1;
        }
    }
    E_SUCCESS
}

#[export_name = "__wrap___wasi_clock_time_get"]
pub extern "C" fn clock_time_get(_id: u32, _precision: u64, result_ptr: *mut u64) -> u16 {
    let ns = if asyncify::in_wizer_init() {
        1_700_000_000_000_000_000u64
    } else {
        unsafe { host_time_ns() }
    };
    unsafe { write_u64(result_ptr as *mut u8, ns) };
    E_SUCCESS
}

#[export_name = "__wrap___wasi_clock_res_get"]
pub extern "C" fn clock_res_get(_id: u32, result_ptr: *mut u64) -> u16 {
    unsafe { write_u64(result_ptr as *mut u8, 1000) };
    E_SUCCESS
}

static mut WIZER_PRNG_STATE: u64 = 0x9E37_79B9_7F4A_7C15;

#[export_name = "__wrap___wasi_random_get"]
pub extern "C" fn random_get(buf_ptr: *mut u8, len: usize) -> u16 {
    if asyncify::in_wizer_init() {
        let dst = unsafe { guest_slice_mut(buf_ptr, len) };
        unsafe {
            for chunk in dst.chunks_mut(8) {
                WIZER_PRNG_STATE = WIZER_PRNG_STATE.wrapping_add(0x9E37_79B9_7F4A_7C15);
                let mut z = WIZER_PRNG_STATE;
                z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
                z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
                z ^= z >> 31;
                let bytes = z.to_le_bytes();
                chunk.copy_from_slice(&bytes[..chunk.len()]);
            }
        }
        return E_SUCCESS;
    }
    let status = unsafe { host_random_bytes(buf_ptr, len) };
    if status == 0 {
        E_SUCCESS
    } else {
        E_NOSYS
    }
}

#[export_name = "__wrap___wasi_poll_oneoff"]
pub extern "C" fn poll_oneoff(
    _in_ptr: *const u8,
    _out_ptr: *mut u8,
    _nsubscriptions: u32,
    nevents_ptr: *mut u32,
) -> u16 {
    unsafe { write_u32(nevents_ptr as *mut u8, 0) };
    E_SUCCESS
}

#[export_name = "__wrap___wasi_proc_exit"]
pub extern "C" fn proc_exit(code: c_int) -> ! {
    if asyncify::in_wizer_init() {
        unsafe { real_wasi_proc_exit(code as u32) }
    }
    unsafe { host_proc_exit(code) }
}

#[export_name = "__wrap___wasi_sched_yield"]
pub extern "C" fn sched_yield() -> u16 {
    E_SUCCESS
}

// ---------------------------------------------------------------------------
// Read-only / unsupported operations
// ---------------------------------------------------------------------------

#[export_name = "__wrap___wasi_fd_advise"]
pub extern "C" fn fd_advise(_fd: u32, _off: u64, _len: u64, _advice: u32) -> u16 {
    E_SUCCESS
}

#[export_name = "__wrap___wasi_fd_datasync"]
pub extern "C" fn fd_datasync(_fd: u32) -> u16 {
    E_SUCCESS
}

#[export_name = "__wrap___wasi_fd_sync"]
pub extern "C" fn fd_sync(_fd: u32) -> u16 {
    E_SUCCESS
}

#[export_name = "__wrap___wasi_fd_fdstat_set_flags"]
pub extern "C" fn fd_fdstat_set_flags(_fd: u32, _flags: u32) -> u16 {
    E_SUCCESS
}

#[export_name = "__wrap___wasi_fd_filestat_set_size"]
pub extern "C" fn fd_filestat_set_size(_fd: u32, _size: u64) -> u16 {
    E_ROFS
}

#[export_name = "__wrap___wasi_fd_renumber"]
pub extern "C" fn fd_renumber(_from: u32, _to: u32) -> u16 {
    E_NOTSUP
}

#[export_name = "__wrap___wasi_path_create_directory"]
pub extern "C" fn path_create_directory(_fd: u32, _path: *const u8) -> u16 {
    E_ROFS
}

#[export_name = "__wrap___wasi_path_remove_directory"]
pub extern "C" fn path_remove_directory(_fd: u32, _path: *const u8) -> u16 {
    E_ROFS
}

#[export_name = "__wrap___wasi_path_unlink_file"]
pub extern "C" fn path_unlink_file(_fd: u32, _path: *const u8) -> u16 {
    E_ROFS
}

#[export_name = "__wrap___wasi_path_rename"]
pub extern "C" fn path_rename(
    _old_fd: u32,
    _old_path: *const u8,
    _new_fd: u32,
    _new_path: *const u8,
) -> u16 {
    E_ROFS
}

#[export_name = "__wrap___wasi_path_link"]
pub extern "C" fn path_link(
    _old_fd: u32,
    _old_flags: u32,
    _old_path: *const u8,
    _new_fd: u32,
    _new_path: *const u8,
) -> u16 {
    E_ROFS
}

#[export_name = "__wrap___wasi_path_symlink"]
pub extern "C" fn path_symlink(_old_path: *const u8, _fd: u32, _new_path: *const u8) -> u16 {
    E_ROFS
}

#[export_name = "__wrap___wasi_path_readlink"]
pub extern "C" fn path_readlink(
    _fd: u32,
    _path: *const u8,
    _buf: *mut u8,
    _buf_len: usize,
    _nread_ptr: *mut u32,
) -> u16 {
    E_NOENT
}

#[export_name = "__wrap___wasi_path_filestat_set_times"]
pub extern "C" fn path_filestat_set_times(
    _fd: u32,
    _flags: u32,
    _path: *const u8,
    _atim: u64,
    _mtim: u64,
    _fst_flags: u32,
) -> u16 {
    E_ROFS
}

#[allow(dead_code)]
fn _keep_c_void_ref(_: *mut c_void) {}
