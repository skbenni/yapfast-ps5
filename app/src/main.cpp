#include "demo_renderer.hpp"

#include <chrono>
#include <cstddef>
#include <ctime>

#include "yap_gfx.hpp"
#include "yap_ipc.hpp"
#include "yap_pad.hpp"
#include "yap_ui.hpp"

extern "C" void yapfast_notify(const char *message) noexcept;
extern "C" void yap_app_log_line(const char *format, ...);
extern "C" std::size_t yap_mem_used();
extern "C" int sceSystemServiceParamGetInt(int id, int *value);

namespace
{
constexpr int kParamTimeFormat = 3; // 0: 12-hour clock, 1: 24-hour clock
constexpr int kParamTimeZone = 4;   // minutes from UTC
constexpr int kParamSummerTime = 5; // 1 while daylight saving time applies

yap::Client *g_client = nullptr;
yap::gfx::Surface *g_surface = nullptr;
yap::Pad g_pad;
unsigned long long g_frames = 0;

unsigned long long now_ms()
{
    using namespace std::chrono;
    return static_cast<unsigned long long>(
        duration_cast<milliseconds>(steady_clock::now().time_since_epoch()).count());
}

yap::ui::Clock system_clock()
{
    yap::ui::Clock clock;
    int value = 0;
    if (sceSystemServiceParamGetInt(kParamTimeZone, &value) >= 0 && value > -24 * 60 && value < 24 * 60)
    {
        clock.offset_minutes = value;
    }
    if (sceSystemServiceParamGetInt(kParamSummerTime, &value) >= 0 && value == 1)
    {
        clock.offset_minutes += 60;
    }
    if (sceSystemServiceParamGetInt(kParamTimeFormat, &value) >= 0)
    {
        clock.h24 = value != 0;
    }
    return clock;
}

void draw_scene(ps5::demo::Canvas &canvas) noexcept
{
    if (g_client == nullptr || g_surface == nullptr)
    {
        return;
    }
    const unsigned long long started = now_ms();
    g_client->poll();
    const yap::PadState pad = g_pad.poll();
    yap::ui::frame(*g_client, pad, *g_surface, now_ms(), static_cast<long long>(std::time(nullptr)));
    canvas.present(g_surface->pixels());
    ++g_frames;
    if (g_frames == 1 || g_frames == 60 || g_frames % 3600 == 0)
    {
        const yap::State &st = g_client->state();
        yap_app_log_line("frame %llu took %llu ms; daemon %s, discord %s, gateway %s, memory %zu KB", g_frames,
                         now_ms() - started, st.linked ? "connected" : "not connected",
                         st.discord_linked ? "linked" : "not linked", st.gateway.c_str(), yap_mem_used() >> 10);
    }
}
} // namespace

int main()
{
    yapfast_notify("Yapfast app entered main");
    yap_app_log_line("----- app start -----");
    g_pad.open();
    yap_app_log_line("pad opened");
    static yap::Client client;
    static yap::gfx::Surface surface;
    g_client = &client;
    g_surface = &surface;
    yap_app_log_line("frame buffer ready (%zu KB in use)", yap_mem_used() >> 10);
    const yap::ui::Clock clock = system_clock();
    yap_app_log_line("clock: UTC%+d min, %s", clock.offset_minutes, clock.h24 ? "24h" : "12h");
    yap::ui::init(client, clock);
    client.poll();
    yap_app_log_line("ui ready, starting renderer");
    ps5::demo::run(draw_scene, "Yapfast ready");
}
