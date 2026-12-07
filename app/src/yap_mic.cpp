// Is a microphone there? The app opens the system microphone for a moment
// to find out; the voice service, a payload, is not allowed to.
#include "yap_mic.hpp"

#include <cstddef>

extern "C"
{
    int sceKernelLoadStartModule(const char *path, std::size_t args, const void *argp, unsigned flags, void *opt,
                                 int *result);
    int sceKernelDlsym(int handle, const char *symbol, void **address);
    int sceUserServiceGetInitialUser(int *user_id);
    void yap_app_log_line(const char *format, ...);
}

namespace yap
{
namespace
{
using InInit = int (*)();
using InOpen = int (*)(int user, unsigned type, unsigned index, unsigned grain, unsigned rate, unsigned format);
using InClose = int (*)(int handle);

InOpen g_open = nullptr;
InClose g_close = nullptr;
bool g_tried = false;

bool load()
{
    if (g_tried)
        return g_open != nullptr;
    g_tried = true;
    int module = -1;
    static const char *const kPaths[] = {"libSceAudioIn.sprx", "/system/common/lib/libSceAudioIn.sprx"};
    for (const char *path : kPaths)
    {
        module = sceKernelLoadStartModule(path, 0, nullptr, 0, nullptr, nullptr);
        yap_app_log_line("mic: load %s -> 0x%08x", path, static_cast<unsigned>(module));
        if (module >= 0)
            break;
    }
    if (module < 0)
        return false;
    void *init = nullptr;
    void *open = nullptr;
    void *close = nullptr;
    sceKernelDlsym(module, "sceAudioInInit", &init);
    sceKernelDlsym(module, "sceAudioInOpen", &open);
    sceKernelDlsym(module, "sceAudioInClose", &close);
    if (open == nullptr || close == nullptr)
    {
        yap_app_log_line("mic: sceAudioInOpen/Close missing");
        return false;
    }
    if (init != nullptr)
        yap_app_log_line("mic: sceAudioInInit -> 0x%08x", static_cast<unsigned>(reinterpret_cast<InInit>(init)()));
    g_open = reinterpret_cast<InOpen>(open);
    g_close = reinterpret_cast<InClose>(close);
    return true;
}
} // namespace

MicStatus mic_check(unsigned &code)
{
    code = 0;
    if (!load())
        return MicStatus::Unavailable;
    int user = -1;
    if (sceUserServiceGetInitialUser(&user) < 0 || user < 0)
        return MicStatus::Unavailable;
    // Voice type, 16 kHz, 256 samples, mono 16-bit: what voice chat asks for.
    const int handle = g_open(user, 0, 0, 256, 16000, 0);
    if (handle < 0)
    {
        code = static_cast<unsigned>(handle);
        return MicStatus::Missing;
    }
    g_close(handle);
    return MicStatus::Ready;
}
} // namespace yap
