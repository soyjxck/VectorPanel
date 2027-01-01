#pragma once

#include <Windows.h>
#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <cstring>

namespace vp {

// This read-only wire format is shared with the Rust desktop application.
// The game only signals presence and menu submissions for its own PID.
enum Flag : uint32_t {
    Menu = 1, Hud = 2, Indicator = 4, Toast = 8, Recording = 16,
    Right = 32, Bottom = 64, RenderFps = 128
};

struct Row {
    char key[32], label[64], detail[96];
};

struct Frame {
    uint32_t magic, size, pid, flags;
    uint64_t tick_ms;
    char menu_hint[64], indicator[128], toast[256], hud[8][64];
    Row rows[6];
};

static_assert(sizeof(Frame) == 2136 && sizeof(Row) == 192);
static_assert(offsetof(Frame, tick_ms) == 16 && offsetof(Frame, menu_hint) == 24);
static_assert(offsetof(Frame, indicator) == 88 && offsetof(Frame, toast) == 216);
static_assert(offsetof(Frame, hud) == 472 && offsetof(Frame, rows) == 984);

template<size_t N>
bool valid_text(const char (&s)[N]) {
    for (int i = 0; i < N; ++i) {
        if (!s[i])
            return !i || MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, s, i, nullptr, 0) > 0;
        if (static_cast<unsigned char>(s[i]) < 32 || s[i] == 127)
            return false;
    }
    return false; // Missing terminator. No untrusted string reaches ImGui.
}

inline bool valid(const Frame &f, DWORD pid, uint64_t now) {
    if (f.magic != 0x31504756 || f.size != sizeof(Frame) || f.pid != pid ||
        f.tick_ms > now || now - f.tick_ms > 1500 || (f.flags & ~255u) ||
        !valid_text(f.menu_hint) || !valid_text(f.indicator) || !valid_text(f.toast))
        return false;
    for (auto &line : f.hud)
        if (!valid_text(line)) return false;
    for (auto &row : f.rows)
        if (!valid_text(row.key) || !valid_text(row.label) || !valid_text(row.detail))
            return false;
    return true;
}

struct Name {
    wchar_t text[80];
    explicit Name(const wchar_t *suffix) {
        swprintf_s(text, L"Local\\VectorPanel.Native.1.%lu.%ls", GetCurrentProcessId(), suffix);
    }
};

struct Handle {
    HANDLE value;
    explicit Handle(HANDLE h) : value(h) {}
    Handle(const Handle &) = delete;
    Handle &operator=(const Handle &) = delete;
    ~Handle() { if (value) CloseHandle(value); }
};

enum class Read { Empty, Contended, Ready };

inline Read snapshot(Frame &out) {
    const Handle mutex(OpenMutexW(SYNCHRONIZE | MUTEX_MODIFY_STATE, FALSE, Name(L"Lock").text));
    if (!mutex.value) return Read::Empty;

    const DWORD acquired = WaitForSingleObject(mutex.value, 0);
    if (acquired == WAIT_TIMEOUT) return Read::Contended;
    if (acquired == WAIT_ABANDONED) ReleaseMutex(mutex.value);
    if (acquired != WAIT_OBJECT_0) return Read::Empty;

    const Handle mapping(OpenFileMappingW(FILE_MAP_READ, FALSE, Name(L"Frame").text));
    const auto view = mapping.value ?
        MapViewOfFile(mapping.value, FILE_MAP_READ, 0, 0, sizeof(Frame)) : nullptr;
    if (view) {
        std::memcpy(&out, view, sizeof(out));
        UnmapViewOfFile(view);
    }
    ReleaseMutex(mutex.value);
    return view && valid(out, GetCurrentProcessId(), GetTickCount64()) ? Read::Ready : Read::Empty;
}

class Reader {
    Frame cached{};
    uint64_t next_read = 0;
    bool ready = false;
    Handle pulse{nullptr};
    Handle menu_drawn{nullptr};

public:
    // Never wait on the game thread. During a write keep the last valid
    // snapshot, subject to the same freshness limit as a new one.
    bool sample(bool foreground, Frame &out) {
        if (!foreground) {
            ready = false;
            next_read = 0;
            return false;
        }
        const auto now = GetTickCount64();
        if (now >= next_read) {
            next_read = now + 32;
            // Advertise draw feedback before the desktop sees our first pulse.
            // Both event handles stay fixed after creation, even on focus loss.
            if (!menu_drawn.value) {
                menu_drawn.value = CreateEventW(nullptr, FALSE, FALSE, Name(L"MenuDrawn").text);
                if (!menu_drawn.value) return false;
            }
            if (!pulse.value)
                pulse.value = CreateEventW(nullptr, FALSE, FALSE, Name(L"Pulse").text);
            Frame incoming;
            switch (snapshot(incoming)) {
            case Read::Ready: cached = incoming; ready = true; break;
            case Read::Empty: ready = false; break;
            case Read::Contended: next_read = now + 1; break;
            }
        }
        if (pulse.value) SetEvent(pulse.value);
        if (!ready || (now > cached.tick_ms && now - cached.tick_ms > 1500))
            return false;
        out = cached;
        return true;
    }

    // Called only after a live menu submission. Sampling a frame or
    // displaying the HUD alone must never acknowledge a menu request.
    void confirm_menu() const {
        if (menu_drawn.value) SetEvent(menu_drawn.value);
    }
};

} // namespace vp
