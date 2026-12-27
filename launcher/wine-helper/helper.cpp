// -*- C++ -*-
// Ginshin Win64 Wine helper.
//
// This is a standalone, readable port of shika's loader.cpp protocol, compiled
// with mingw-w64 at build time and embedded into the launcher. It is run by the
// selected Wine binary with:
//
//   --inject --process <exe> --dll <win_dll_path> --game-dir <win_game_dir>
//   --unload --process <exe> --dll-name <basename>
//
// Exit codes:
//   0  operation succeeded (injection submitted/already running, or unload OK)
//   1  injection/unload operation failed
//   2  invalid command line
//   3  target Windows process lookup failed (missing, ambiguous, snapshot)
//
// Startup protocol inside the target x64 process:
//   LoadLibraryA(win_dll_path)
//   GetProcAddress(module, MAKEINTRESOURCEA(1))
//   entry("shika|v1|1|<win_game_dir>")
// Return codes: 0 = OK, 1247 = already running, 87 = invalid parameter,
// 8 = thread-pool submit failed.
#include <windows.h>
#include <tlhelp32.h>

#include <cstdint>
#include <cstdio>
#include <cstring>
#include <string>
#include <vector>

namespace {

struct RemoteContext
{
    unsigned long long dll_path;         //  0
    unsigned long long load_library;     //  8
    unsigned long long get_proc_address; // 16
    unsigned long long cmdline;          // 24
    unsigned long long module;           // 32  out: LoadLibraryA result
    unsigned long long entry;            // 40  out: GetProcAddress(ordinal 1)
    unsigned long long result;           // 48  out: export return value
    unsigned long long reserved;         // 56
};
static_assert(sizeof(RemoteContext) == 64, "remote context layout");

// x64 remote call stub (Microsoft x64 calling convention):
//   rcx = &RemoteContext
// Performs LoadLibraryA -> GetProcAddress(ordinal 1) -> entry(cmdline) in one
// remote call so the 64-bit HMODULE is written back instead of truncated by
// GetExitCodeThread's 32-bit DWORD.
const unsigned char kStub[] = {
    0x53,                               // push rbx
    0x48, 0x83, 0xEC, 0x20,             // sub  rsp, 0x20 (shadow space)
    0x48, 0x8B, 0xD9,                   // mov  rbx, rcx
    0x48, 0x8B, 0x0B,                   // mov  rcx, [rbx]        ; dll_path
    0x48, 0x8B, 0x43, 0x08,             // mov  rax, [rbx+8]      ; LoadLibraryA
    0xFF, 0xD0,                         // call rax
    0x48, 0x89, 0x43, 0x20,             // mov  [rbx+32], rax     ; module
    0x48, 0x85, 0xC0,                   // test rax, rax
    0x74, 0x23,                         // jz   done
    0x48, 0x8B, 0xC8,                   // mov  rcx, rax
    0x48, 0xC7, 0xC2, 0x01, 0x00, 0x00, 0x00, // mov rdx, 1       ; ordinal
    0x48, 0x8B, 0x43, 0x10,             // mov  rax, [rbx+16]     ; GetProcAddress
    0xFF, 0xD0,                         // call rax
    0x48, 0x89, 0x43, 0x28,             // mov  [rbx+40], rax     ; entry
    0x48, 0x85, 0xC0,                   // test rax, rax
    0x74, 0x0A,                         // jz   done
    0x48, 0x8B, 0x4B, 0x18,             // mov  rcx, [rbx+24]     ; cmdline
    0xFF, 0xD0,                         // call rax
    0x48, 0x89, 0x43, 0x30,             // mov  [rbx+48], rax     ; result
    0x48, 0x83, 0xC4, 0x20,             // done: add rsp, 0x20
    0x5B,                               // pop  rbx
    0xC3,                               // ret
};

struct OwnedHandle {
    HANDLE value;
    explicit OwnedHandle(HANDLE h) : value(h) {}
    ~OwnedHandle() { if (value && value != INVALID_HANDLE_VALUE) CloseHandle(value); }
    OwnedHandle(const OwnedHandle&) = delete;
    OwnedHandle& operator=(const OwnedHandle&) = delete;
};

void print_usage(FILE* out)
{
    std::fprintf(out,
        "usage: ginshin-wine-helper --inject --process <exe> --dll <win_dll_path> --game-dir <win_game_dir>\n"
        "       ginshin-wine-helper --unload --process <exe> --dll-name <basename>\n"
        "exit codes: 0 ok, 1 operation failed, 2 usage error, 3 process lookup failed\n");
}

int usage_error(const char* message)
{
    std::fprintf(stderr, "[!] %s\n", message);
    print_usage(stderr);
    return 2;
}

bool widen_utf8(const std::string& text, std::wstring& out)
{
    out.clear();
    if (text.empty()) return false;
    const int length = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS,
                                           text.data(), static_cast<int>(text.size()),
                                           nullptr, 0);
    if (length <= 0) return false;
    out.resize(static_cast<size_t>(length));
    return MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS,
                               text.data(), static_cast<int>(text.size()),
                               &out[0], length) == length;
}

DWORD find_unique_process(const std::string& process_name, const std::wstring& expected)
{
    HANDLE raw = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
    if (raw == INVALID_HANDLE_VALUE) {
        std::fprintf(stderr, "[!] process snapshot failed: %lu\n", GetLastError());
        return 0;
    }
    OwnedHandle snapshot(raw);
    PROCESSENTRY32W row{};
    row.dwSize = sizeof(row);
    std::vector<DWORD> matches;
    if (Process32FirstW(raw, &row)) {
        do {
            if (_wcsicmp(row.szExeFile, expected.c_str()) == 0)
                matches.push_back(row.th32ProcessID);
        } while (Process32NextW(raw, &row));
    }
    if (matches.empty()) {
        std::fprintf(stderr, "[!] process not found in this Wine prefix: %s\n", process_name.c_str());
        return 0;
    }
    if (matches.size() != 1) {
        std::fprintf(stderr, "[!] multiple matching Windows PIDs for %s:", process_name.c_str());
        for (DWORD pid : matches) std::fprintf(stderr, " %lu", pid);
        std::fprintf(stderr, "; refusing ambiguous target\n");
        return 0;
    }
    return matches[0];
}

void* remote_alloc_write(HANDLE proc, const void* data, size_t len, DWORD prot)
{
    void* p = VirtualAllocEx(proc, nullptr, len, MEM_COMMIT | MEM_RESERVE, prot);
    if (!p) return nullptr;
    if (data && len && !WriteProcessMemory(proc, p, data, len, nullptr)) {
        VirtualFreeEx(proc, p, 0, MEM_RELEASE);
        return nullptr;
    }
    return p;
}

DWORD remote_call(HANDLE proc, void* fn, void* arg)
{
    HANDLE th = CreateRemoteThread(proc, nullptr, 0,
                                   reinterpret_cast<LPTHREAD_START_ROUTINE>(fn), arg, 0, nullptr);
    if (!th) return 0xFFFFFFFF;
    WaitForSingleObject(th, 30000);
    DWORD rc = 0;
    GetExitCodeThread(th, &rc);
    CloseHandle(th);
    return rc;
}

bool inject_and_start(HANDLE proc, const std::string& dll_path,
                      const std::string& game_dir)
{
    const std::string cmdline = "shika|v1|1|" + game_dir;
    std::printf("[*] dll             = %s\n", dll_path.c_str());
    std::printf("[*] game dir        = %s\n", game_dir.c_str());
    std::printf("[..] calling export ordinal 1 with cmdline: %s\n", cmdline.c_str());

    void* remote_dll = remote_alloc_write(proc, dll_path.c_str(), dll_path.size() + 1,
                                          PAGE_READWRITE);
    void* remote_cmd = remote_alloc_write(proc, cmdline.c_str(), cmdline.size() + 1,
                                          PAGE_READWRITE);
    void* remote_stub = remote_alloc_write(proc, kStub, sizeof(kStub),
                                           PAGE_EXECUTE_READWRITE);
    if (!remote_dll || !remote_cmd || !remote_stub) {
        std::fprintf(stderr, "[!] remote allocation failed: %lu\n", GetLastError());
        return false;
    }

    HMODULE k32 = GetModuleHandleA("kernel32.dll");
    auto load_library = k32 ? GetProcAddress(k32, "LoadLibraryA") : nullptr;
    auto get_proc_address = k32 ? GetProcAddress(k32, "GetProcAddress") : nullptr;
    if (!load_library || !get_proc_address) {
        std::fprintf(stderr, "[!] kernel32 exports not found: %lu\n", GetLastError());
        return false;
    }

    RemoteContext ctx{};
    ctx.dll_path = reinterpret_cast<unsigned long long>(remote_dll);
    ctx.load_library = reinterpret_cast<unsigned long long>(load_library);
    ctx.get_proc_address = reinterpret_cast<unsigned long long>(get_proc_address);
    ctx.cmdline = reinterpret_cast<unsigned long long>(remote_cmd);

    void* remote_ctx = remote_alloc_write(proc, &ctx, sizeof(ctx), PAGE_READWRITE);
    if (!remote_ctx) {
        std::fprintf(stderr, "[!] remote context allocation failed: %lu\n", GetLastError());
        return false;
    }

    const DWORD thread_rc = remote_call(proc, remote_stub, remote_ctx);
    if (thread_rc == 0xFFFFFFFF) {
        std::fprintf(stderr, "[!] CreateRemoteThread failed: %lu\n", GetLastError());
        return false;
    }
    if (thread_rc == STILL_ACTIVE) {
        std::fprintf(stderr, "[!] remote startup thread timed out\n");
        return false;
    }

    RemoteContext out{};
    SIZE_T read = 0;
    if (!ReadProcessMemory(proc, remote_ctx, &out, sizeof(out), &read) ||
        read != sizeof(out)) {
        std::fprintf(stderr, "[!] ReadProcessMemory(context) failed: %lu\n", GetLastError());
        return false;
    }
    if (!out.module) {
        std::fprintf(stderr, "[!] LoadLibraryA returned NULL\n");
        return false;
    }
    std::printf("[ok] module base in target = 0x%llX\n",
                static_cast<unsigned long long>(out.module));
    if (!out.entry) {
        std::fprintf(stderr, "[!] GetProcAddress(ordinal 1) failed in target\n");
        return false;
    }
    std::printf("[ok] ordinal 1 entry = 0x%llX\n",
                static_cast<unsigned long long>(out.entry));

    const DWORD rc = thread_rc;
    std::printf("[<-] start() returned %lu  ", rc);
    switch (rc) {
        case 0:
            std::printf("(OK: submitted, DLL is running on a thread-pool thread)\n");
            std::printf("[ok] DLL started (start returned 0)\n");
            return true;
        case 1247:
            std::printf("(already running, duplicate call rejected)\n");
            std::printf("[ok] DLL already running (start returned 1247)\n");
            return true;
        case 87:
            std::printf("(ERROR_INVALID_PARAMETER: empty argument)\n");
            break;
        case 8:
            std::printf("(ERROR_NOT_ENOUGH_MEMORY: thread-pool submit failed)\n");
            break;
        default:
            std::printf("(unknown return value)\n");
            break;
    }
    std::fprintf(stderr, "[!] DLL entry rejected startup: %lu\n", rc);
    return false;
}

struct LoadedModule {
    std::uintptr_t base = 0;
    DWORD size = 0;
};

bool find_loaded_module(DWORD pid, const std::wstring& expected,
                        const std::string& display_name, LoadedModule& module)
{
    module = {};
    HANDLE raw = INVALID_HANDLE_VALUE;
    for (unsigned i = 0; i < 10; ++i) {
        raw = CreateToolhelp32Snapshot(TH32CS_SNAPMODULE | TH32CS_SNAPMODULE32, pid);
        if (raw != INVALID_HANDLE_VALUE || GetLastError() != ERROR_BAD_LENGTH) break;
        Sleep(10);
    }
    OwnedHandle snapshot(raw);
    if (raw == INVALID_HANDLE_VALUE) {
        std::fprintf(stderr, "[!] module snapshot failed: %lu\n", GetLastError());
        return false;
    }
    MODULEENTRY32W row{};
    row.dwSize = sizeof(row);
    BOOL more = Module32FirstW(raw, &row);
    while (more) {
        if (_wcsicmp(row.szModule, expected.c_str()) == 0) {
            if (module.base) {
                std::fprintf(stderr, "[!] multiple %s images; unload target is ambiguous\n",
                             display_name.c_str());
                return false;
            }
            module.base = reinterpret_cast<std::uintptr_t>(row.modBaseAddr);
            module.size = row.modBaseSize;
        }
        row.dwSize = sizeof(row);
        more = Module32NextW(raw, &row);
    }
    const DWORD error = GetLastError();
    if (error != ERROR_NO_MORE_FILES) {
        std::fprintf(stderr, "[!] module enumeration failed: %lu\n", error);
        return false;
    }
    return true;
}

bool read_image(HANDLE proc, const LoadedModule& module, DWORD rva, void* out, SIZE_T size)
{
    if (rva >= module.size || size > module.size - rva ||
        module.base > UINTPTR_MAX - module.size)
        return false;
    SIZE_T read = 0;
    return ReadProcessMemory(proc, reinterpret_cast<const void*>(module.base + rva),
                             out, size, &read) && read == size;
}

void* find_unload_export(HANDLE proc, const LoadedModule& module)
{
    IMAGE_DOS_HEADER dos{};
    IMAGE_NT_HEADERS64 nt{};
    if (!read_image(proc, module, 0, &dos, sizeof(dos)) ||
        dos.e_magic != IMAGE_DOS_SIGNATURE || dos.e_lfanew <= 0 ||
        !read_image(proc, module, static_cast<DWORD>(dos.e_lfanew), &nt, sizeof(nt)) ||
        nt.Signature != IMAGE_NT_SIGNATURE ||
        nt.FileHeader.Machine != IMAGE_FILE_MACHINE_AMD64 ||
        nt.FileHeader.SizeOfOptionalHeader < sizeof(IMAGE_OPTIONAL_HEADER64) ||
        nt.OptionalHeader.Magic != IMAGE_NT_OPTIONAL_HDR64_MAGIC ||
        nt.OptionalHeader.SizeOfImage != module.size ||
        nt.OptionalHeader.NumberOfRvaAndSizes <= IMAGE_DIRECTORY_ENTRY_EXPORT)
        return nullptr;
    const auto& directory = nt.OptionalHeader.DataDirectory[IMAGE_DIRECTORY_ENTRY_EXPORT];
    IMAGE_EXPORT_DIRECTORY table{};
    if (!directory.VirtualAddress || directory.Size < sizeof(table) ||
        directory.VirtualAddress >= module.size ||
        directory.Size > module.size - directory.VirtualAddress ||
        !read_image(proc, module, directory.VirtualAddress, &table, sizeof(table)) ||
        !table.NumberOfNames || table.NumberOfNames > 65536 ||
        !table.NumberOfFunctions || table.NumberOfFunctions > 65536)
        return nullptr;
    const auto fits = [&module](DWORD rva, SIZE_T length) {
        return rva && rva < module.size && length <= module.size - rva;
    };
    if (!fits(table.AddressOfNames, SIZE_T(table.NumberOfNames) * sizeof(DWORD)) ||
        !fits(table.AddressOfNameOrdinals, SIZE_T(table.NumberOfNames) * sizeof(WORD)) ||
        !fits(table.AddressOfFunctions, SIZE_T(table.NumberOfFunctions) * sizeof(DWORD)))
        return nullptr;
    constexpr char expected[] = "shika_unload";
    for (DWORD i = 0; i < table.NumberOfNames; ++i) {
        DWORD name_rva = 0;
        if (!read_image(proc, module, table.AddressOfNames + i * sizeof(DWORD),
                        &name_rva, sizeof(name_rva)))
            return nullptr;
        char name[sizeof(expected)]{};
        if (!name_rva || !read_image(proc, module, name_rva, name, sizeof(name)) ||
            std::memcmp(name, expected, sizeof(expected)))
            continue;
        WORD ordinal = 0;
        DWORD entry_rva = 0;
        if (!read_image(proc, module, table.AddressOfNameOrdinals + i * sizeof(WORD),
                        &ordinal, sizeof(ordinal)) ||
            ordinal >= table.NumberOfFunctions ||
            !read_image(proc, module, table.AddressOfFunctions + ordinal * sizeof(DWORD),
                        &entry_rva, sizeof(entry_rva)) ||
            !fits(entry_rva, 1))
            return nullptr;
        // A forwarded export is not a DLL-owned worker-thread entry.
        if (entry_rva >= directory.VirtualAddress &&
            entry_rva - directory.VirtualAddress < directory.Size)
            return nullptr;
        auto* entry = reinterpret_cast<void*>(module.base + entry_rva);
        MEMORY_BASIC_INFORMATION memory{};
        if (VirtualQueryEx(proc, entry, &memory, sizeof(memory)) != sizeof(memory) ||
            memory.State != MEM_COMMIT ||
            (memory.Protect & (PAGE_GUARD | PAGE_NOACCESS)) ||
            !(memory.Protect & (PAGE_EXECUTE | PAGE_EXECUTE_READ |
                                PAGE_EXECUTE_READWRITE | PAGE_EXECUTE_WRITECOPY)))
            return nullptr;
        return entry;
    }
    return nullptr;
}

bool unload_running(DWORD pid, const std::wstring& dll_name, const std::string& display_name)
{
    static_assert(sizeof(void*) == 8, "helper requires x64");
    char mutex_name[64]{};
    std::snprintf(mutex_name, sizeof(mutex_name), "Local\\shika_unload_%lu", pid);
    OwnedHandle mutex(CreateMutexA(nullptr, FALSE, mutex_name));
    if (!mutex.value) {
        std::fprintf(stderr, "[!] unload request mutex failed: %lu\n", GetLastError());
        return false;
    }
    const DWORD lock = WaitForSingleObject(mutex.value, 0);
    if (lock != WAIT_OBJECT_0 && lock != WAIT_ABANDONED) {
        std::fprintf(stderr,
                     "[!] another loader unload request is active, or its mutex is unavailable\n");
        return false;
    }
    struct ReleaseLock {
        HANDLE mutex;
        ~ReleaseLock() { ReleaseMutex(mutex); }
    } release_lock{mutex.value};

    LoadedModule module;
    if (!find_loaded_module(pid, dll_name, display_name, module)) return false;
    if (!module.base) {
        std::printf("[ok] %s is not loaded; nothing to unload\n", display_name.c_str());
        return true;
    }
    OwnedHandle proc(OpenProcess(PROCESS_CREATE_THREAD | PROCESS_QUERY_INFORMATION |
                                 PROCESS_VM_OPERATION | PROCESS_VM_WRITE | PROCESS_VM_READ,
                                 FALSE, pid));
    if (!proc.value) {
        std::fprintf(stderr, "[!] OpenProcess(%lu) failed: %lu\n", pid, GetLastError());
        return false;
    }
    void* entry = find_unload_export(proc.value, module);
    if (!entry) {
        std::fprintf(stderr,
                     "[!] no valid x64 shika_unload export in the loaded image; no unload attempted\n");
        return false;
    }
    std::printf("[*] pid=%lu %s=0x%llX shika_unload=%p\n", pid, display_name.c_str(),
                static_cast<unsigned long long>(module.base), entry);
    OwnedHandle worker(CreateRemoteThread(proc.value, nullptr, 0,
        reinterpret_cast<LPTHREAD_START_ROUTINE>(entry), nullptr, 0, nullptr));
    if (!worker.value) {
        std::fprintf(stderr, "[!] unload worker creation failed: %lu\n", GetLastError());
        return false;
    }
    const DWORD wait = WaitForSingleObject(worker.value, 30000);
    if (wait != WAIT_OBJECT_0) {
        if (wait == WAIT_TIMEOUT)
            std::fprintf(stderr,
                         "[!] unload worker still running after 30000 ms; it was NOT terminated; do not issue another request while it runs\n");
        else
            std::fprintf(stderr,
                         "[!] unload worker wait failed: %lu; worker completion is unknown\n",
                         GetLastError());
        return false;
    }
    DWORD status = ERROR_GEN_FAILURE;
    if (!GetExitCodeThread(worker.value, &status)) {
        std::fprintf(stderr, "[!] unload worker exit-code query failed: %lu\n", GetLastError());
        return false;
    }
    std::printf("[<-] shika_unload worker exit code = %lu\n", status);
    if (status != ERROR_SUCCESS) {
        switch (status) {
        case ERROR_BUSY:
            std::fprintf(stderr, "[!] cleanup busy; DLL retained; check Dragon.log before retry\n");
            break;
        case ERROR_TIMEOUT:
            std::fprintf(stderr, "[!] game-thread restore timeout; DLL retained\n");
            break;
        case ERROR_WRITE_FAULT:
            std::fprintf(stderr, "[!] hook/patch restoration failed; DLL retained\n");
            break;
        case ERROR_INVALID_PARAMETER:
            std::fprintf(stderr, "[!] unload parameter rejected\n");
            break;
        case ERROR_GEN_FAILURE:
            std::fprintf(stderr, "[!] cleanup exception; DLL retained\n");
            break;
        default:
            std::fprintf(stderr,
                         "[!] unexpected error/exception exit code; inspect target state and Dragon.log\n");
            break;
        }
        return false;
    }
    LoadedModule remaining;
    if (!find_loaded_module(pid, dll_name, display_name, remaining)) {
        std::fprintf(stderr,
                     "[!] cleanup returned success, but module removal verification failed\n");
        return false;
    }
    if (remaining.base) {
        std::printf("[ok] cleanup succeeded; %s remains mapped (additional loader references may exist)\n",
                    display_name.c_str());
        std::printf("[*] no forced FreeLibrary and no automatic repeat; other reference owners must release their own references\n");
    } else {
        std::printf("[ok] cleanup succeeded; %s is no longer mapped\n",
                    display_name.c_str());
    }
    return true;
}

struct Options {
    enum class Mode { None, Inject, Unload } mode = Mode::None;
    std::string process;
    std::string dll;
    std::string dll_name;
    std::string game_dir;
};

bool set_value(const char* option, const char* value, std::string& out, std::string& error)
{
    if (!value || !*value) {
        error = std::string(option) + " requires a non-empty value";
        return false;
    }
    if (!out.empty()) {
        error = std::string(option) + " specified more than once";
        return false;
    }
    out = value;
    return true;
}

int parse_options(int argc, char** argv, Options& options, bool& help)
{
    help = false;
    std::string error;
    for (int i = 1; i < argc; ++i) {
        const std::string arg = argv[i];
        if (arg == "--help" || arg == "-h") {
            help = true;
            return 0;
        }
        if (arg == "--inject") {
            if (options.mode != Options::Mode::None) {
                std::fprintf(stderr, "[!] choose exactly one of --inject or --unload\n");
                return 2;
            }
            options.mode = Options::Mode::Inject;
            continue;
        }
        if (arg == "--unload") {
            if (options.mode != Options::Mode::None) {
                std::fprintf(stderr, "[!] choose exactly one of --inject or --unload\n");
                return 2;
            }
            options.mode = Options::Mode::Unload;
            continue;
        }
        std::string* target = nullptr;
        if (arg == "--process") target = &options.process;
        else if (arg == "--dll") target = &options.dll;
        else if (arg == "--dll-name") target = &options.dll_name;
        else if (arg == "--game-dir") target = &options.game_dir;
        if (!target) {
            std::fprintf(stderr, "[!] unknown argument: %s\n", arg.c_str());
            print_usage(stderr);
            return 2;
        }
        if (i + 1 >= argc) {
            std::fprintf(stderr, "[!] %s requires a value\n", arg.c_str());
            print_usage(stderr);
            return 2;
        }
        if (!set_value(arg.c_str(), argv[++i], *target, error)) {
            std::fprintf(stderr, "[!] %s\n", error.c_str());
            print_usage(stderr);
            return 2;
        }
    }
    if (options.mode == Options::Mode::None) {
        std::fprintf(stderr, "[!] choose --inject or --unload\n");
        print_usage(stderr);
        return 2;
    }
    if (options.process.empty()) {
        std::fprintf(stderr, "[!] --process is required\n");
        print_usage(stderr);
        return 2;
    }
    if (options.mode == Options::Mode::Inject) {
        if (options.dll.empty() || options.game_dir.empty() || !options.dll_name.empty()) {
            std::fprintf(stderr,
                         "[!] --inject requires --dll and --game-dir (and does not take --dll-name)\n");
            print_usage(stderr);
            return 2;
        }
    } else {
        if (options.dll_name.empty() || !options.dll.empty() || !options.game_dir.empty()) {
            std::fprintf(stderr,
                         "[!] --unload requires --dll-name (and does not take --dll or --game-dir)\n");
            print_usage(stderr);
            return 2;
        }
        if (options.dll_name.find_first_of("\\/") != std::string::npos) {
            std::fprintf(stderr, "[!] --dll-name must be a bare file name\n");
            return 2;
        }
    }
    return 0;
}

} // namespace

int main(int argc, char** argv)
{
    Options options;
    bool help = false;
    const int parsed = parse_options(argc, argv, options, help);
    if (parsed != 0) return parsed;
    if (help) {
        print_usage(stdout);
        return 0;
    }

    std::wstring process_wide;
    if (!widen_utf8(options.process, process_wide)) {
        std::fprintf(stderr, "[!] invalid process name encoding\n");
        return 3;
    }
    const DWORD pid = find_unique_process(options.process, process_wide);
    if (!pid) return 3;
    std::printf("[*] target process    = %s (Windows PID %lu)\n",
                options.process.c_str(), pid);

    if (options.mode == Options::Mode::Inject) {
        if (GetFileAttributesA(options.dll.c_str()) == INVALID_FILE_ATTRIBUTES) {
            std::fprintf(stderr, "[!] DLL not found: %s (error %lu)\n",
                         options.dll.c_str(), GetLastError());
            return 1;
        }
        OwnedHandle proc(OpenProcess(PROCESS_ALL_ACCESS, FALSE, pid));
        if (!proc.value) {
            std::fprintf(stderr, "[!] OpenProcess(%lu) failed: %lu\n", pid, GetLastError());
            return 1;
        }
        std::printf("[..] injecting\n");
        return inject_and_start(proc.value, options.dll, options.game_dir) ? 0 : 1;
    }

    std::wstring dll_wide;
    if (!widen_utf8(options.dll_name, dll_wide)) {
        std::fprintf(stderr, "[!] invalid DLL name encoding\n");
        return 2;
    }
    return unload_running(pid, dll_wide, options.dll_name) ? 0 : 1;
}
