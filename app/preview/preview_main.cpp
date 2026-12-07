// Renders the PS5 UI on a PC into BMP files: build with scripts/preview-ui.sh.
#include <cstdio>
#include <string>

#include "yap_gfx.hpp"
#include "yap_ipc.hpp"
#include "yap_ui.hpp"

int main(int argc, char **argv)
{
    const char *scenes[] = {"login", "login-qr", "login-log", "login-2fa", "chat", "chat-call", "voice", "call", "call-dm", "actions", "keyboard", "friends", "dm", "settings", "rail"};
    const std::string out = argc > 1 ? argv[1] : ".";
    for (const char *scene : scenes)
    {
        yap::Client client;
        yap::gfx::Surface surface;
        yap::ui::init(client, {60, true});
        const long long unix_now = 1765130400; // 2025-12-07 18:00 UTC
        yap::ui::frame(client, {}, surface, 1000, unix_now);
        yap::ui::preview_scene(client, scene);
        for (int i = 0; i < 40; ++i)
            yap::ui::frame(client, {}, surface, 2000 + i * 16, unix_now);
        const std::string path = out + "/" + scene + ".bmp";
        std::FILE *file = std::fopen(path.c_str(), "wb");
        if (!file)
            return 1;
        const int w = yap::gfx::kWidth, h = yap::gfx::kHeight;
        const unsigned size = 54u + static_cast<unsigned>(w * h * 3);
        unsigned char header[54] = {'B', 'M'};
        auto put = [&](int at, unsigned v) { for (int i = 0; i < 4; ++i) header[at + i] = static_cast<unsigned char>(v >> (8 * i)); };
        put(2, size); put(10, 54); put(14, 40); put(18, static_cast<unsigned>(w)); put(22, static_cast<unsigned>(h));
        header[26] = 1; header[28] = 24;
        std::fwrite(header, 1, 54, file);
        for (int y = h - 1; y >= 0; --y)
            for (int x = 0; x < w; ++x)
            {
                const std::uint32_t p = surface.pixels()[static_cast<std::size_t>(y) * w + x];
                const unsigned char bgr[3] = {static_cast<unsigned char>(p >> 16), static_cast<unsigned char>(p >> 8), static_cast<unsigned char>(p)};
                std::fwrite(bgr, 1, 3, file);
            }
        std::fclose(file);
        std::printf("%s\n", path.c_str());
    }
}
