/* One-shot Wine window adjustment, invoked only on repeated DXVK recreations. */
#include <windows.h>

static int dimension(const char *key) {
    char buf[8];
    DWORD n = GetEnvironmentVariableA(key, buf, sizeof(buf));
    if (!n || n > 5) return 0;
    int v = 0;
    for (DWORD i = 0; i < n; ++i) {
        if (buf[i] < '0' || buf[i] > '9') return 0;
        v = 10 * v + buf[i] - '0';
    }
    return v;
}

static BOOL matches_game(HWND window, const WCHAR *name) {
    DWORD pid = 0, length = MAX_PATH;
    WCHAR path[MAX_PATH];
    GetWindowThreadProcessId(window, &pid);
    HANDLE process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, FALSE, pid);
    if (!process) return FALSE;
    BOOL ok = QueryFullProcessImageNameW(process, 0, path, &length);
    CloseHandle(process);
    if (!ok) return FALSE;
    while (length && path[length-1] != '\\' && path[length-1] != '/') --length;
    return !lstrcmpiW(path + length, name);
}

static BOOL windowed(HWND w) {
    return IsWindowVisible(w) && !IsIconic(w) && !IsZoomed(w) &&
           (GetWindowLongW(w, GWL_STYLE) & WS_CAPTION) == WS_CAPTION;
}

static int adjust(void) {
    int width = dimension("GS_BUFFER_WIDTH"), height = dimension("GS_BUFFER_HEIGHT");
    BOOL cn = dimension("GS_CN") == 1;
    HWND w = FindWindowW(L"UnityWndClass", cn ? L"\x539f\x795e" : L"Genshin Impact");
    RECT client, outer, check;
    if (width < 640 || height < 360 || !w || !windowed(w) ||
        !matches_game(w, cn ? L"YuanShen.exe" : L"GenshinImpact.exe") ||
        !GetClientRect(w, &client) || !GetWindowRect(w, &outer)) return 2;
    int dx = width - client.right, dy = height - client.bottom;
    if (!dx && !dy) return 0;
    int max_x = min(16, width / 100), max_y = min(16, height / 100);
    if (dx < -max_x || dx > max_x || dy < -max_y || dy > max_y) return 3;
    Sleep(350);
    if (!windowed(w) || GetForegroundWindow() != w || !GetClientRect(w, &check) ||
        !EqualRect(&check, &client) || !GetWindowRect(w, &check) || !EqualRect(&check, &outer)) return 4;
    if (!SetWindowPos(w, NULL, 0, 0, outer.right - outer.left + dx, outer.bottom - outer.top + dy,
                      SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS)) return 5;
    Sleep(500);
    return GetClientRect(w, &check) && check.right == width && check.bottom == height ? 0 : 6;
}

void entry(void) {
    SetProcessDPIAware();
    ExitProcess(adjust());
}
