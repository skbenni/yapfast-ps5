// Stand-in for the socket client: the PC preview draws the UI from sample data.
#include "yap_ipc.hpp"

#include <cmath>
#include <cstdio>

namespace yap
{
Client::~Client() = default;
void Client::poll() {}
void Client::queue(const std::string &verb, const std::vector<std::string> &) { std::printf("  command: %s\n", verb.c_str()); }
void Client::join_last() { queue("join"); }
void Client::join(unsigned long long, unsigned long long, const std::string &) { queue("join"); }
void Client::leave() { queue("leave"); }
void Client::set_mute(bool) { queue("mute"); }
void Client::set_deafen(bool) { queue("deafen"); }
void Client::set_volume(unsigned long long, int) { queue("volume"); }
void Client::link_discord() { queue("auth_start"); }
void Client::link_discord_token(const std::string &) { queue("auth_token"); }
void Client::link_discord_token_page() { queue("auth_token_page"); }
void Client::link_discord_password(const std::string &, const std::string &) { queue("auth_password"); }
void Client::send_discord_mfa(const std::string &) { queue("auth_mfa"); }
void Client::cancel_discord_link() { queue("auth_cancel"); }
void Client::logout() { queue("logout"); }
void Client::request_guilds() { queue("guilds"); }
void Client::request_dms() { queue("dms"); }
void Client::request_friends() { queue("friends"); }
void Client::request_channels(const std::string &guild) { state_.channels_guild = guild; queue("channels"); }
void Client::request_messages(const std::string &channel) { state_.messages_channel = channel; queue("history"); }
void Client::request_older(const std::string &, const std::string &) { queue("older"); }
void Client::request_pins(const std::string &) { queue("pins"); }
void Client::send_message(const std::string &, const std::string &, const std::string &) { queue("message"); }
void Client::edit_message(const std::string &, const std::string &, const std::string &) { queue("edit"); }
void Client::delete_message(const std::string &, const std::string &) { queue("delete"); }
void Client::react(const std::string &, const std::string &, const std::string &, bool) { queue("react"); }
void Client::typing(const std::string &) {}
void Client::ack(const std::string &, const std::string &) {}
void Client::open_dm(const std::string &) { queue("open_dm"); }
void Client::set_status(const std::string &status) { state_.me.status = status; }
void Client::focus(const std::string &, const std::string &) {}
void Client::accept_friend(const std::string &, bool) { queue("friend_accept"); }

// Made-up pictures so the preview exercises the image path.
gfx::ImageRef Client::image(const std::string &kind, const std::string &id, const std::string &)
{
    const std::string key = kind + ":" + id;
    auto found = images_.find(key);
    if (found != images_.end())
        return found->second;
    unsigned h = 2166136261u;
    for (unsigned char ch : key)
        h = (h ^ ch) * 16777619u;
    if (kind == "guild" && (h & 1u))
    {
        images_[key] = nullptr;
        return nullptr;
    }
    auto image = std::make_shared<gfx::Image>();
    image->w = image->h = 64;
    image->px.resize(64 * 64);
    const gfx::Col a = 0x400000u * (h & 3u) + 0x5040C0u + (h >> 8 & 0x3f3f3fu);
    const gfx::Col b = 0x10C0A0u + (h >> 4 & 0x3f2f1fu);
    for (int y = 0; y < 64; ++y)
        for (int x = 0; x < 64; ++x)
        {
            const float d = std::sqrt(static_cast<float>((x - 32) * (x - 32) + (y - 24) * (y - 24)));
            gfx::Col c = gfx::mix(a, b, (x + y) * 2);
            if (d < 13.0f || (y > 42 && std::fabs(static_cast<float>(x - 32)) < 24.0f - (y - 42) * 0.2f))
                c = gfx::mix(c, 0xFFFFFF, 190);
            image->px[static_cast<std::size_t>(y) * 64 + x] = c;
        }
    images_[key] = image;
    return image;
}
} // namespace yap
