use super::{Operation, Reporter};
use super::super::*;
use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::Debug::{ReadProcessMemory, WriteProcessMemory};
use windows_sys::Win32::System::Diagnostics::ToolHelp::*;
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
use windows_sys::Win32::System::Memory::*;
use windows_sys::Win32::System::Threading::*;

const WIN_ERROR_SUCCESS: u32 = 0;
const WIN_ERROR_NO_MORE_FILES: u32 = 18;
const WIN_ERROR_BAD_LENGTH: u32 = 24;
const WIN_ERROR_GEN_FAILURE: u32 = 31;
const WIN_ERROR_WRITE_FAULT: u32 = 29;
const WIN_ERROR_INVALID_PARAMETER: u32 = 87;
const WIN_ERROR_BUSY: u32 = 170;
const WIN_ERROR_TIMEOUT: u32 = 1460;
const THREAD_STILL_ACTIVE: u32 = 259;
const WAIT_OBJECT_ZERO: u32 = 0;
const WAIT_ABANDONED_ZERO: u32 = 0x80;
const WAIT_TIMEOUT_ZERO: u32 = 0x102;

#[derive(Default, Clone, Copy)]
#[repr(C)]
struct RemoteContext {
    dll_path: u64,
    load_library: u64,
    get_proc_address: u64,
    cmdline: u64,
    module: u64,
    entry: u64,
    result: u64,
    reserved: u64,
}
const _: [(); 64] = [(); size_of::<RemoteContext>()];

const STUB: &[u8] = &[
    0x53, 0x48, 0x83, 0xEC, 0x20, 0x48, 0x8B, 0xD9, 0x48, 0x8B, 0x0B, 0x48, 0x8B, 0x43, 0x08, 0xFF,
    0xD0, 0x48, 0x89, 0x43, 0x20, 0x48, 0x85, 0xC0, 0x74, 0x23, 0x48, 0x8B, 0xC8, 0x48, 0xC7, 0xC2,
    0x01, 0x00, 0x00, 0x00, 0x48, 0x8B, 0x43, 0x10, 0xFF, 0xD0, 0x48, 0x89, 0x43, 0x28, 0x48, 0x85,
    0xC0, 0x74, 0x0A, 0x48, 0x8B, 0x4B, 0x18, 0xFF, 0xD0, 0x48, 0x89, 0x43, 0x30, 0x48, 0x83, 0xC4,
    0x20, 0x5B, 0xC3,
];

struct OwnedHandle(HANDLE);
impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

#[derive(Clone, Copy, Default)]
struct LoadedModule {
    base: usize,
    size: u32,
}

#[derive(Clone, Copy)]
#[repr(C)]
struct ImageDosHeader {
    e_magic: u16,
    e_cblp: u16,
    e_cp: u16,
    e_crlc: u16,
    e_cparhdr: u16,
    e_minalloc: u16,
    e_maxalloc: u16,
    e_ss: u16,
    e_sp: u16,
    e_csum: u16,
    e_ip: u16,
    e_cs: u16,
    e_lfarlc: u16,
    e_ovno: u16,
    e_res: [u16; 4],
    e_oemid: u16,
    e_oeminfo: u16,
    e_res2: [u16; 10],
    e_lfanew: i32,
}
#[derive(Clone, Copy)]
#[repr(C)]
struct ImageFileHeader {
    machine: u16,
    number_of_sections: u16,
    time_date_stamp: u32,
    pointer_to_symbol_table: u32,
    number_of_symbols: u32,
    size_of_optional_header: u16,
    characteristics: u16,
}
#[derive(Clone, Copy)]
#[repr(C)]
struct ImageDataDirectory {
    virtual_address: u32,
    size: u32,
}
#[derive(Clone, Copy)]
#[repr(C)]
struct ImageOptionalHeader64 {
    magic: u16,
    major_linker_version: u8,
    minor_linker_version: u8,
    size_of_code: u32,
    size_of_initialized_data: u32,
    size_of_uninitialized_data: u32,
    address_of_entry_point: u32,
    base_of_code: u32,
    image_base: u64,
    section_alignment: u32,
    file_alignment: u32,
    major_operating_system_version: u16,
    minor_operating_system_version: u16,
    major_image_version: u16,
    minor_image_version: u16,
    major_subsystem_version: u16,
    minor_subsystem_version: u16,
    win32_version_value: u32,
    size_of_image: u32,
    size_of_headers: u32,
    checksum: u32,
    subsystem: u16,
    dll_characteristics: u16,
    size_of_stack_reserve: u64,
    size_of_stack_commit: u64,
    size_of_heap_reserve: u64,
    size_of_heap_commit: u64,
    loader_flags: u32,
    number_of_rva_and_sizes: u32,
    data_directory: [ImageDataDirectory; 16],
}
#[derive(Clone, Copy)]
#[repr(C)]
struct ImageNtHeaders64 {
    signature: u32,
    file_header: ImageFileHeader,
    optional_header: ImageOptionalHeader64,
}
#[derive(Clone, Copy)]
#[repr(C)]
struct ImageExportDirectory {
    characteristics: u32,
    time_date_stamp: u32,
    major_version: u16,
    minor_version: u16,
    name: u32,
    base: u32,
    number_of_functions: u32,
    number_of_names: u32,
    address_of_functions: u32,
    address_of_names: u32,
    address_of_name_ordinals: u32,
}

pub(super) fn execute(
    cfg: &Config,
    operation: Operation,
    _layout: &Layout,
    dll: &Path,
    game_dir: &Path,
    reporter: &mut Reporter<'_>,
) -> Result<String> {
    match operation {
        Operation::Inject => inject(cfg, dll, game_dir, reporter),
        Operation::Unload => {
            let name = dll
                .file_name()
                .and_then(|name| name.to_str())
                .filter(|name| !name.is_empty())
                .context("DLL 路径缺少文件名")?
                .to_owned();
            unload(cfg, &name, reporter)
        }
    }
}

fn find_unique_process(process_name: &str, reporter: &mut Reporter<'_>) -> Result<u32> {
    unsafe {
        let raw = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if raw == INVALID_HANDLE_VALUE {
            let error = GetLastError();
            reporter.line(&format!("[!] process snapshot failed: {error}"));
            bail!("process snapshot failed: {error}");
        }
        let snapshot = OwnedHandle(raw);
        let mut row: PROCESSENTRY32W = zeroed();
        row.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let mut matches = Vec::new();
        if Process32FirstW(snapshot.0, &mut row) != 0 {
            loop {
                let end = row
                    .szExeFile
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(row.szExeFile.len());
                let name = String::from_utf16_lossy(&row.szExeFile[..end]);
                if name.eq_ignore_ascii_case(process_name) {
                    matches.push(row.th32ProcessID);
                }
                row.dwSize = size_of::<PROCESSENTRY32W>() as u32;
                if Process32NextW(snapshot.0, &mut row) == 0 {
                    break;
                }
            }
        }
        if matches.is_empty() {
            reporter.line(&format!(
                "[!] process not found in this Wine prefix: {process_name}"
            ));
            bail!("process not found: {process_name}");
        }
        if matches.len() != 1 {
            let list = matches
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(", ");
            reporter.line(&format!(
                "[!] multiple matching Windows PIDs for {process_name}: {list}; refusing ambiguous target"
            ));
            bail!("multiple matching Windows PIDs for {process_name}: {list}");
        }
        Ok(matches[0])
    }
}

unsafe fn remote_alloc_write(proc: HANDLE, data: &[u8], protect: u32) -> Result<*mut c_void> {
    unsafe {
        let address = VirtualAllocEx(
            proc,
            null(),
            data.len(),
            MEM_COMMIT | MEM_RESERVE,
            protect,
        );
        if address.is_null() {
            bail!("remote allocation failed: {}", GetLastError());
        }
        let mut written = 0usize;
        if WriteProcessMemory(
            proc,
            address,
            data.as_ptr() as *const c_void,
            data.len(),
            &mut written,
        ) == 0
            || written != data.len()
        {
            let error = GetLastError();
            VirtualFreeEx(proc, address, 0, MEM_RELEASE);
            bail!("WriteProcessMemory failed: {error}");
        }
        Ok(address)
    }
}

unsafe fn thread_start(address: *const c_void) -> Option<unsafe extern "system" fn(*mut c_void) -> u32> {
    if address.is_null() {
        None
    } else {
        Some(unsafe {
            std::mem::transmute::<*const c_void, unsafe extern "system" fn(*mut c_void) -> u32>(
                address,
            )
        })
    }
}

fn inject(
    cfg: &Config,
    dll: &Path,
    game_dir: &Path,
    reporter: &mut Reporter<'_>,
) -> Result<String> {
    let pid = find_unique_process(cfg.region.exe(), reporter)?;
    reporter.line(&format!(
        "[*] target process    = {} (Windows PID {pid})",
        cfg.region.exe()
    ));
    let dll_abs = if dll.is_absolute() {
        dll.to_path_buf()
    } else {
        std::env::current_dir()?.join(dll)
    };
    let dll_text = dll_abs
        .to_str()
        .context("DLL 路径不是有效 UTF-8")?
        .to_owned();
    let game_text = game_dir
        .to_str()
        .context("游戏目录不是有效 UTF-8")?
        .to_owned();
    let cmdline = format!("shika|v1|1|{game_text}");
    reporter.line(&format!("[*] dll             = {dll_text}"));
    reporter.line(&format!("[*] game dir        = {game_text}"));
    reporter.line(&format!(
        "[..] calling export ordinal 1 with cmdline: {cmdline}"
    ));
    unsafe {
        let raw_proc = OpenProcess(PROCESS_ALL_ACCESS, 0, pid);
        if raw_proc.is_null() {
            let error = GetLastError();
            reporter.line(&format!("[!] OpenProcess({pid}) failed: {error}"));
            bail!("OpenProcess({pid}) failed: {error}");
        }
        let proc_handle = OwnedHandle(raw_proc);
        let proc = proc_handle.0;
        let mut dll_bytes = dll_text.as_bytes().to_vec();
        dll_bytes.push(0);
        let mut cmd_bytes = cmdline.as_bytes().to_vec();
        cmd_bytes.push(0);
        let remote_dll = remote_alloc_write(proc, &dll_bytes, PAGE_READWRITE)?;
        let remote_cmd = remote_alloc_write(proc, &cmd_bytes, PAGE_READWRITE)?;
        let remote_stub = remote_alloc_write(proc, STUB, PAGE_EXECUTE_READWRITE)?;
        let k32 = GetModuleHandleA(b"kernel32.dll\0".as_ptr());
        if k32.is_null() {
            let error = GetLastError();
            reporter.line(&format!("[!] kernel32 module not found: {error}"));
            bail!("kernel32 module not found: {error}");
        }
        let load_library = GetProcAddress(k32, b"LoadLibraryA\0".as_ptr());
        let get_proc_address = GetProcAddress(k32, b"GetProcAddress\0".as_ptr());
        let load_addr = load_library.map_or(0, |function| function as usize as u64);
        let get_proc_addr = get_proc_address.map_or(0, |function| function as usize as u64);
        if load_addr == 0 || get_proc_addr == 0 {
            let error = GetLastError();
            reporter.line(&format!("[!] kernel32 exports not found: {error}"));
            bail!("kernel32 exports not found: {error}");
        }
        let ctx = RemoteContext {
            dll_path: remote_dll as usize as u64,
            load_library: load_addr,
            get_proc_address: get_proc_addr,
            cmdline: remote_cmd as usize as u64,
            ..Default::default()
        };
        let ctx_bytes =
            std::slice::from_raw_parts(&ctx as *const RemoteContext as *const u8, size_of::<RemoteContext>());
        let remote_ctx = remote_alloc_write(proc, ctx_bytes, PAGE_READWRITE)?;
        let worker = CreateRemoteThread(
            proc,
            null(),
            0,
            thread_start(remote_stub as *const c_void),
            remote_ctx,
            0,
            null_mut(),
        );
        if worker.is_null() {
            let error = GetLastError();
            reporter.line(&format!("[!] CreateRemoteThread failed: {error}"));
            bail!("CreateRemoteThread failed: {error}");
        }
        let worker = OwnedHandle(worker);
        WaitForSingleObject(worker.0, 30000);
        let mut thread_rc = 0u32;
        if GetExitCodeThread(worker.0, &mut thread_rc) == 0 {
            let error = GetLastError();
            reporter.line(&format!("[!] GetExitCodeThread failed: {error}"));
            bail!("GetExitCodeThread failed: {error}");
        }
        if thread_rc == THREAD_STILL_ACTIVE {
            reporter.line("[!] remote startup thread timed out");
            bail!("remote startup thread timed out");
        }
        let mut out = RemoteContext::default();
        let mut read = 0usize;
        if ReadProcessMemory(
            proc,
            remote_ctx as *const c_void,
            &mut out as *mut RemoteContext as *mut c_void,
            size_of::<RemoteContext>(),
            &mut read,
        ) == 0
            || read != size_of::<RemoteContext>()
        {
            let error = GetLastError();
            reporter.line(&format!("[!] ReadProcessMemory(context) failed: {error}"));
            bail!("ReadProcessMemory(context) failed: {error}");
        }
        if out.module == 0 {
            reporter.line("[!] LoadLibraryA returned NULL");
            bail!("LoadLibraryA returned NULL");
        }
        reporter.line(&format!(
            "[ok] module base in target = 0x{:X}",
            out.module
        ));
        if out.entry == 0 {
            reporter.line("[!] GetProcAddress(ordinal 1) failed in target");
            bail!("GetProcAddress(ordinal 1) failed in target");
        }
        reporter.line(&format!("[ok] ordinal 1 entry = 0x{:X}", out.entry));
        let rc = thread_rc;
        let message = match rc {
            0 => {
                reporter.line("[<-] start() returned 0  (OK: submitted, DLL is running on a thread-pool thread)");
                reporter.line("[ok] DLL started (start returned 0)");
                return Ok("DLL started (start returned 0)".into());
            }
            1247 => {
                reporter.line("[<-] start() returned 1247  (already running, duplicate call rejected)");
                reporter.line("[ok] DLL already running (start returned 1247)");
                return Ok("DLL already running (start returned 1247)".into());
            }
            87 => "(ERROR_INVALID_PARAMETER: empty argument)".to_owned(),
            8 => "(ERROR_NOT_ENOUGH_MEMORY: thread-pool submit failed)".to_owned(),
            _ => "(unknown return value)".to_owned(),
        };
        reporter.line(&format!("[<-] start() returned {rc}  {message}"));
        reporter.line(&format!("[!] DLL entry rejected startup: {rc}"));
        bail!("DLL entry rejected startup: {rc}");
    }
}

unsafe fn read_image<T>(
    proc: HANDLE,
    module: LoadedModule,
    rva: u32,
    out: &mut T,
) -> bool {
    let length = size_of::<T>();
    if rva >= module.size
        || length > (module.size - rva) as usize
        || module.base > usize::MAX - module.size as usize
    {
        return false;
    }
    let mut read = 0usize;
    unsafe {
        ReadProcessMemory(
            proc,
            (module.base + rva as usize) as *const c_void,
            out as *mut T as *mut c_void,
            length,
            &mut read,
        ) != 0
            && read == length
    }
}

fn find_loaded_module(
    pid: u32,
    dll_name: &str,
    reporter: &mut Reporter<'_>,
) -> Result<LoadedModule> {
    let mut raw = INVALID_HANDLE_VALUE;
    let mut last_error = 0u32;
    for attempt in 0..10 {
        raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPMODULE | TH32CS_SNAPMODULE32, pid) };
        if raw != INVALID_HANDLE_VALUE {
            break;
        }
        last_error = unsafe { GetLastError() };
        if last_error != WIN_ERROR_BAD_LENGTH {
            break;
        }
        if attempt != 9 {
            unsafe { Sleep(10) };
        }
    }
    if raw == INVALID_HANDLE_VALUE {
        reporter.line(&format!("[!] module snapshot failed: {last_error}"));
        bail!("module snapshot failed: {last_error}");
    }
    let snapshot = OwnedHandle(raw);
    let mut module = LoadedModule::default();
    unsafe {
        let mut row: MODULEENTRY32W = zeroed();
        row.dwSize = size_of::<MODULEENTRY32W>() as u32;
        let mut more = Module32FirstW(snapshot.0, &mut row) != 0;
        while more {
            let end = row
                .szModule
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(row.szModule.len());
            let name = String::from_utf16_lossy(&row.szModule[..end]);
            if name.eq_ignore_ascii_case(dll_name) {
                if module.base != 0 {
                    reporter.line(&format!(
                        "[!] multiple {dll_name} images; unload target is ambiguous"
                    ));
                    bail!("multiple {dll_name} images; unload target is ambiguous");
                }
                module.base = row.modBaseAddr as usize;
                module.size = row.modBaseSize;
            }
            row.dwSize = size_of::<MODULEENTRY32W>() as u32;
            more = Module32NextW(snapshot.0, &mut row) != 0;
        }
        let error = GetLastError();
        if error != WIN_ERROR_NO_MORE_FILES {
            reporter.line(&format!("[!] module enumeration failed: {error}"));
            bail!("module enumeration failed: {error}");
        }
    }
    Ok(module)
}

fn find_unload_export(proc: HANDLE, module: LoadedModule) -> Option<*const c_void> {
    unsafe {
        let mut dos: ImageDosHeader = zeroed();
        if !read_image(proc, module, 0, &mut dos)
            || dos.e_magic != 0x5a4d
            || dos.e_lfanew <= 0
        {
            return None;
        }
        let mut nt: ImageNtHeaders64 = zeroed();
        if !read_image(proc, module, dos.e_lfanew as u32, &mut nt)
            || nt.signature != 0x0000_4550
            || nt.file_header.machine != 0x8664
            || (nt.file_header.size_of_optional_header as usize) < size_of::<ImageOptionalHeader64>()
            || nt.optional_header.magic != 0x20b
            || nt.optional_header.size_of_image != module.size
            || nt.optional_header.number_of_rva_and_sizes == 0
        {
            return None;
        }
        let directory = nt.optional_header.data_directory[0];
        let mut table: ImageExportDirectory = zeroed();
        if directory.virtual_address == 0
            || directory.size < size_of::<ImageExportDirectory>() as u32
            || directory.virtual_address >= module.size
            || directory.size > module.size - directory.virtual_address
            || !read_image(proc, module, directory.virtual_address, &mut table)
            || table.number_of_names == 0
            || table.number_of_names > 65536
            || table.number_of_functions == 0
            || table.number_of_functions > 65536
        {
            return None;
        }
        let fits = |rva: u32, length: usize| {
            rva != 0
                && rva < module.size
                && length <= (module.size - rva) as usize
        };
        if !fits(
            table.address_of_names,
            table.number_of_names as usize * size_of::<u32>(),
        ) || !fits(
            table.address_of_name_ordinals,
            table.number_of_names as usize * size_of::<u16>(),
        ) || !fits(
            table.address_of_functions,
            table.number_of_functions as usize * size_of::<u32>(),
        ) {
            return None;
        }
        const EXPECTED: &[u8; 13] = b"shika_unload\0";
        for index in 0..table.number_of_names {
            let mut name_rva = 0u32;
            if !read_image(
                proc,
                module,
                table.address_of_names + index * size_of::<u32>() as u32,
                &mut name_rva,
            ) {
                return None;
            }
            if name_rva == 0 {
                continue;
            }
            let mut name = [0u8; 13];
            if !read_image(proc, module, name_rva, &mut name)
                || &name != EXPECTED
            {
                continue;
            }
            let mut ordinal = 0u16;
            if !read_image(
                proc,
                module,
                table.address_of_name_ordinals + index * size_of::<u16>() as u32,
                &mut ordinal,
            ) || ordinal as u32 >= table.number_of_functions
            {
                return None;
            }
            let mut entry_rva = 0u32;
            if !read_image(
                proc,
                module,
                table.address_of_functions + ordinal as u32 * size_of::<u32>() as u32,
                &mut entry_rva,
            ) || !fits(entry_rva, 1)
            {
                return None;
            }
            if entry_rva >= directory.virtual_address
                && entry_rva - directory.virtual_address < directory.size
            {
                return None;
            }
            let entry = (module.base + entry_rva as usize) as *const c_void;
            let mut memory: MEMORY_BASIC_INFORMATION = zeroed();
            if VirtualQueryEx(
                proc,
                entry,
                &mut memory,
                size_of::<MEMORY_BASIC_INFORMATION>(),
            ) != size_of::<MEMORY_BASIC_INFORMATION>()
                || memory.State != MEM_COMMIT
                || (memory.Protect & (PAGE_GUARD | PAGE_NOACCESS)) != 0
                || (memory.Protect
                    & (PAGE_EXECUTE
                        | PAGE_EXECUTE_READ
                        | PAGE_EXECUTE_READWRITE
                        | PAGE_EXECUTE_WRITECOPY))
                    == 0
            {
                return None;
            }
            return Some(entry);
        }
        None
    }
}

struct ReleaseMutex(HANDLE);
impl Drop for ReleaseMutex {
    fn drop(&mut self) {
        ReleaseMutex(self.0);
    }
}

fn unload(cfg: &Config, dll_name: &str, reporter: &mut Reporter<'_>) -> Result<String> {
    let pid = find_unique_process(cfg.region.exe(), reporter)?;
    reporter.line(&format!(
        "[*] target process    = {} (Windows PID {pid})",
        cfg.region.exe()
    ));
    unsafe {
        let mutex_name = format!("Local\\shika_unload_{pid}\0");
        let raw_mutex = CreateMutexA(null(), 0, mutex_name.as_ptr());
        if raw_mutex.is_null() {
            let error = GetLastError();
            reporter.line(&format!("[!] unload request mutex failed: {error}"));
            bail!("unload request mutex failed: {error}");
        }
        let mutex = OwnedHandle(raw_mutex);
        let lock = WaitForSingleObject(mutex.0, 0);
        if lock != WAIT_OBJECT_ZERO && lock != WAIT_ABANDONED_ZERO {
            reporter.line(
                "[!] another loader unload request is active, or its mutex is unavailable",
            );
            bail!("another loader unload request is active, or its mutex is unavailable");
        }
        let _release = ReleaseMutex(mutex.0);
        let module = find_loaded_module(pid, dll_name, reporter)?;
        if module.base == 0 {
            reporter.line(&format!(
                "[ok] {dll_name} is not loaded; nothing to unload"
            ));
            return Ok(format!("{dll_name} 未加载，无需卸载"));
        }
        let raw_proc = OpenProcess(
            PROCESS_CREATE_THREAD
                | PROCESS_QUERY_INFORMATION
                | PROCESS_VM_OPERATION
                | PROCESS_VM_WRITE
                | PROCESS_VM_READ,
            0,
            pid,
        );
        if raw_proc.is_null() {
            let error = GetLastError();
            reporter.line(&format!("[!] OpenProcess({pid}) failed: {error}"));
            bail!("OpenProcess({pid}) failed: {error}");
        }
        let proc_handle = OwnedHandle(raw_proc);
        let proc = proc_handle.0;
        let Some(entry) = find_unload_export(proc, module) else {
            reporter.line(
                "[!] no valid x64 shika_unload export in the loaded image; no unload attempted",
            );
            bail!("no valid x64 shika_unload export in the loaded image; no unload attempted");
        };
        reporter.line(&format!(
            "[*] pid={pid} {dll_name}=0x{:X} shika_unload=0x{:X}",
            module.base, entry as usize
        ));
        let worker = CreateRemoteThread(
            proc,
            null(),
            0,
            thread_start(entry),
            null_mut(),
            0,
            null_mut(),
        );
        if worker.is_null() {
            let error = GetLastError();
            reporter.line(&format!("[!] unload worker creation failed: {error}"));
            bail!("unload worker creation failed: {error}");
        }
        let worker = OwnedHandle(worker);
        let wait = WaitForSingleObject(worker.0, 30000);
        if wait != WAIT_OBJECT_ZERO {
            if wait == WAIT_TIMEOUT_ZERO {
                reporter.line(
                    "[!] unload worker still running after 30000 ms; it was NOT terminated; do not issue another request while it runs",
                );
                bail!("unload worker still running after 30000 ms");
            }
            let error = GetLastError();
            reporter.line(&format!(
                "[!] unload worker wait failed: {error}; worker completion is unknown"
            ));
            bail!("unload worker wait failed: {error}");
        }
        let mut status = WIN_ERROR_GEN_FAILURE;
        if GetExitCodeThread(worker.0, &mut status) == 0 {
            let error = GetLastError();
            reporter.line(&format!(
                "[!] unload worker exit-code query failed: {error}"
            ));
            bail!("unload worker exit-code query failed: {error}");
        }
        reporter.line(&format!(
            "[<-] shika_unload worker exit code = {status}"
        ));
        if status != WIN_ERROR_SUCCESS {
            let detail = match status {
                WIN_ERROR_BUSY => "cleanup busy; DLL retained; check Dragon.log before retry",
                WIN_ERROR_TIMEOUT => "game-thread restore timeout; DLL retained",
                WIN_ERROR_WRITE_FAULT => "hook/patch restoration failed; DLL retained",
                WIN_ERROR_INVALID_PARAMETER => "unload parameter rejected",
                WIN_ERROR_GEN_FAILURE => "cleanup exception; DLL retained",
                _ => "unexpected error/exception exit code; inspect target state and Dragon.log",
            };
            reporter.line(&format!("[!] {detail}"));
            bail!("{detail}");
        }
        let remaining = find_loaded_module(pid, dll_name, reporter)?;
        if remaining.base != 0 {
            reporter.line(&format!(
                "[ok] cleanup succeeded; {dll_name} remains mapped (additional loader references may exist)"
            ));
            reporter.line(
                "[*] no forced FreeLibrary and no automatic repeat; other reference owners must release their own references",
            );
            Ok(format!("{dll_name} 卸载完成，但模块仍被其他引用持有"))
        } else {
            reporter.line(&format!(
                "[ok] cleanup succeeded; {dll_name} is no longer mapped"
            ));
            Ok(format!("{dll_name} 已完全卸载"))
        }
    }
}
