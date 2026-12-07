// Memory for the PS5 app.
//
// The app's libc heap is small: an 8 MB frame buffer from malloc already
// fails, and the boilerplate's operator new then traps (SIGILL). So every
// C++ allocation of the app comes from one block of direct memory, mapped
// cacheable for the CPU, with a first-fit free list. scripts/prepare-app.sh
// points the boilerplate's operator new and delete here. malloc stays the
// fallback when the block cannot be had or is full.
//
// Also: a small log file, /data/yapfast/app.log, for finding out on the
// console what the app did before something went wrong.

#include <atomic>
#include <cstdarg>
#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <initializer_list>

extern "C"
{
    std::size_t sceKernelGetDirectMemorySize();
    int sceKernelAllocateDirectMemory(std::int64_t search_start, std::int64_t search_end, std::size_t length,
                                      std::size_t alignment, int memory_type, std::int64_t *physical_address);
    int sceKernelMapDirectMemory(void **address, std::size_t length, int protection, int flags,
                                 std::int64_t physical_address, std::size_t alignment);
    int sceKernelOpen(const char *path, int flags, int mode);
    std::int64_t sceKernelWrite(int fd, const void *data, std::size_t size);
    int sceKernelClose(int fd);
    void *malloc(std::size_t size);
    void free(void *address);
    int posix_memalign(void **address, std::size_t alignment, std::size_t size);
}

extern "C" void yap_app_log_line(const char *format, ...);

namespace
{
constexpr std::size_t kArenaBytes = 192u << 20;
constexpr std::size_t kMapAlignment = 0x200000;
constexpr int kWriteBackOnion = 0;
constexpr int kWriteCombineGarlic = 3;
constexpr int kProtection = 0x33;
constexpr std::size_t kUnit = 16;
constexpr std::uint32_t kMagic = 0x59415046; // "YAPF"

// Every block starts with this. A block handed out with an alignment past
// kUnit gets a second header right before the address handed out, whose
// `back` leads to the real one.
struct Header
{
    std::size_t size; // the whole block, header included
    std::uint32_t magic;
    std::uint32_t back; // bytes back to the real header; 0 in a real one
};
static_assert(sizeof(Header) == kUnit);

struct Free
{
    std::size_t size;
    Free *next;
};

// Freed small blocks wait in bins by size, for quick reuse without walking
// the free list; the UI makes many small strings every frame.
constexpr std::size_t kSmall = 1024;
Free *g_bins[kSmall / kUnit + 1] = {};

std::uint8_t *g_base = nullptr;
std::uint8_t *g_end = nullptr;
Free *g_free = nullptr;
bool g_tried = false;
std::atomic_flag g_lock = ATOMIC_FLAG_INIT;
std::size_t g_used = 0;
std::size_t g_peak = 0;

struct Lock
{
    Lock()
    {
        while (g_lock.test_and_set(std::memory_order_acquire))
        {
        }
    }
    ~Lock() { g_lock.clear(std::memory_order_release); }
};

std::size_t round_up(std::size_t value, std::size_t to) { return (value + to - 1) / to * to; }

void open_arena()
{
    g_tried = true;
    const std::size_t pool = sceKernelGetDirectMemorySize();
    for (const int type : {kWriteBackOnion, kWriteCombineGarlic})
    {
        std::int64_t physical = 0;
        int result = sceKernelAllocateDirectMemory(0, static_cast<std::int64_t>(pool), kArenaBytes, kMapAlignment,
                                                   type, &physical);
        if (result < 0)
        {
            yap_app_log_line("memory: direct allocation type %d failed: 0x%08x", type, result);
            continue;
        }
        void *mapped = nullptr;
        result = sceKernelMapDirectMemory(&mapped, kArenaBytes, kProtection, 0, physical, kMapAlignment);
        if (result < 0 || mapped == nullptr)
        {
            yap_app_log_line("memory: mapping type %d failed: 0x%08x", type, result);
            continue;
        }
        g_base = static_cast<std::uint8_t *>(mapped);
        g_end = g_base + kArenaBytes;
        g_free = reinterpret_cast<Free *>(g_base);
        g_free->size = kArenaBytes;
        g_free->next = nullptr;
        yap_app_log_line("memory: %zu MB of direct memory (type %d, pool %zu MB)", kArenaBytes >> 20, type,
                         pool >> 20);
        return;
    }
    yap_app_log_line("memory: no direct memory; using malloc");
}

bool owned(const void *address)
{
    const auto *byte = static_cast<const std::uint8_t *>(address);
    return g_base != nullptr && byte >= g_base && byte < g_end;
}

void *take(std::size_t size, std::size_t alignment)
{
    if (alignment < kUnit)
        alignment = kUnit;
    // Room for the header, the payload and any shift to the alignment.
    const std::size_t need = round_up(sizeof(Header) + size + (alignment > kUnit ? alignment : 0), kUnit);
    if (alignment == kUnit && need <= kSmall && g_bins[need / kUnit] != nullptr)
    {
        Free *block = g_bins[need / kUnit];
        g_bins[need / kUnit] = block->next;
        auto *header = reinterpret_cast<Header *>(block);
        header->size = need;
        header->magic = kMagic;
        header->back = 0;
        g_used += need;
        if (g_used > g_peak)
            g_peak = g_used;
        return reinterpret_cast<std::uint8_t *>(header) + sizeof(Header);
    }
    Free **link = &g_free;
    while (*link != nullptr && (*link)->size < need)
        link = &(*link)->next;
    Free *block = *link;
    if (block == nullptr)
        return nullptr;
    std::size_t taken = block->size;
    if (block->size - need >= 64)
    {
        auto *rest = reinterpret_cast<Free *>(reinterpret_cast<std::uint8_t *>(block) + need);
        rest->size = block->size - need;
        rest->next = block->next;
        *link = rest;
        taken = need;
    }
    else
    {
        *link = block->next;
    }
    auto *header = reinterpret_cast<Header *>(block);
    header->size = taken;
    header->magic = kMagic;
    header->back = 0;
    std::uint8_t *payload = reinterpret_cast<std::uint8_t *>(header) + sizeof(Header);
    if (alignment > kUnit)
    {
        const auto at = reinterpret_cast<std::uintptr_t>(payload);
        const std::uintptr_t aligned = round_up(at, alignment);
        if (aligned != at)
        {
            payload = reinterpret_cast<std::uint8_t *>(aligned);
            auto *redirect = reinterpret_cast<Header *>(payload - sizeof(Header));
            redirect->size = 0;
            redirect->magic = kMagic;
            redirect->back = static_cast<std::uint32_t>(reinterpret_cast<std::uint8_t *>(redirect) -
                                                        reinterpret_cast<std::uint8_t *>(header));
        }
    }
    g_used += taken;
    if (g_used > g_peak)
        g_peak = g_used;
    return payload;
}

void give(void *address)
{
    auto *header = reinterpret_cast<Header *>(static_cast<std::uint8_t *>(address) - sizeof(Header));
    if (header->magic != kMagic)
        return; // not ours, or already freed: leave it rather than corrupt the list
    if (header->back != 0)
        header = reinterpret_cast<Header *>(reinterpret_cast<std::uint8_t *>(header) - header->back);
    if (header->magic != kMagic || header->back != 0)
        return;
    const std::size_t size = header->size;
    header->magic = 0;
    g_used -= size;
    auto *block = reinterpret_cast<Free *>(header);
    block->size = size;
    if (size <= kSmall)
    {
        block->next = g_bins[size / kUnit];
        g_bins[size / kUnit] = block;
        return;
    }
    // Keep the list in address order and join neighbours.
    Free *previous = nullptr;
    Free *next = g_free;
    while (next != nullptr && next < block)
    {
        previous = next;
        next = next->next;
    }
    block->next = next;
    if (next != nullptr && reinterpret_cast<std::uint8_t *>(block) + block->size == reinterpret_cast<std::uint8_t *>(next))
    {
        block->size += next->size;
        block->next = next->next;
    }
    if (previous != nullptr)
    {
        if (reinterpret_cast<std::uint8_t *>(previous) + previous->size == reinterpret_cast<std::uint8_t *>(block))
        {
            previous->size += block->size;
            previous->next = block->next;
        }
        else
        {
            previous->next = block;
        }
    }
    else
    {
        g_free = block;
    }
}
} // namespace

extern "C" void yap_app_log_line(const char *format, ...)
{
    char text[512];
    va_list args;
    va_start(args, format);
    int length = std::vsnprintf(text, sizeof text - 1, format, args);
    va_end(args);
    if (length < 0)
        return;
    if (length > static_cast<int>(sizeof text) - 2)
        length = static_cast<int>(sizeof text) - 2;
    text[length] = '\n';
    // O_WRONLY | O_CREAT | O_APPEND
    const int fd = sceKernelOpen("/data/yapfast/app.log", 0x0001 | 0x0200 | 0x0008, 0666);
    if (fd < 0)
        return;
    (void)sceKernelWrite(fd, text, static_cast<std::size_t>(length) + 1);
    (void)sceKernelClose(fd);
}

extern "C" void *yap_mem_alloc(std::size_t size, std::size_t alignment)
{
    {
        Lock lock;
        if (!g_tried)
            open_arena();
        if (g_base != nullptr)
        {
            if (void *address = take(size, alignment))
                return address;
        }
    }
    void *address = nullptr;
    if (alignment <= kUnit)
        address = malloc(size);
    else if (posix_memalign(&address, alignment, size) != 0)
        address = nullptr;
    if (address == nullptr)
        yap_app_log_line("memory: OUT OF MEMORY for %zu bytes (arena in use %zu MB, peak %zu MB)", size,
                         g_used >> 20, g_peak >> 20);
    return address;
}

extern "C" void yap_mem_free(void *address)
{
    if (address == nullptr)
        return;
    if (owned(address))
    {
        Lock lock;
        give(address);
        return;
    }
    free(address);
}

extern "C" std::size_t yap_mem_used() { return g_used; }
