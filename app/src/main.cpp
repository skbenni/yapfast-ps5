#include "demo_renderer.hpp"

#include <chrono>
#include <ctime>

#include "yap_gfx.hpp"
#include "yap_ipc.hpp"
#include "yap_pad.hpp"
#include "yap_ui.hpp"

extern "C" void yapfast_notify(const char *message) noexcept;
extern "C" int sceSystemServiceParamGetInt(int id, int *value);

namespace
{
constexpr int kParamTimeFormat = 3; // 0: 12-hour clock, 1: 24-hour clock
constexpr int kParamTimeZone = 4;   // minutes from UTC
constexpr int kParamSummerTime = 5; // 1 while daylight saving time applies

yap::Client *g_client = nullptr;
yap::gfx::Surface *g_surface = nullptr;
yap::Pad g_pad;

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
    g_client->poll();
    const yap::PadState pad = g_pad.poll();
    yap::ui::frame(*g_client, pad, *g_surface, now_ms(), static_cast<long long>(std::time(nullptr)));
    canvas.present(g_surface->pixels());
}
} // namespace

int main()
{
    yapfast_notify("Yapfast app entered main");
    g_pad.open();
    static yap::Client client;
    static yap::gfx::Surface surface;
    g_client = &client;
    g_surface = &surface;
    yap::ui::init(client, system_clock());
    client.poll();
    ps5::demo::run(draw_scene, "Yapfast ready");
}
