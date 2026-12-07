#include "yap_ui.hpp"

#include <algorithm>
#include <cctype>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <map>
#include <set>
#include <string>
#include <vector>

#include "yap_wire.hpp"

namespace yap::ui
{
namespace
{
using namespace gfx;

// ---------------------------------------------------------------- palette
constexpr Col kBg0 = 0x0A0B10;
constexpr Col kBg1 = 0x10121A;
constexpr Col kBg2 = 0x161923;
constexpr Col kBg3 = 0x1F2331;
constexpr Col kBg4 = 0x2A2F41;
constexpr Col kLine = 0x242939;
constexpr Col kText = 0xEEF0F8;
constexpr Col kMuted = 0x9EA4BA;
constexpr Col kFaint = 0x62697F;
constexpr Col kAccent = 0x7C6CFF;
constexpr Col kAccent2 = 0x45C4F0;
constexpr Col kAccentSoft = 0xC4BDFF;
constexpr Col kGreen = 0x3DDC97;
constexpr Col kRed = 0xF2545B;
constexpr Col kAmber = 0xF5B841;
constexpr Col kWhite = 0xFFFFFF;

constexpr Col kAvatarColors[] = {0x6C5CE7, 0x00B894, 0xE17055, 0x0984E3, 0xE84393, 0xFDCB6E, 0x00CEC9, 0xA29BFE};
constexpr Col kNameColors[] = {0xEEF0F8, 0xA8E6CF, 0xFFD3B6, 0xC4BDFF, 0x9AD7FF, 0xFFAAA5, 0xFDE29B, 0xB8F2E6};

// ---------------------------------------------------------------- layout
constexpr int kW = gfx::kWidth;
constexpr int kH = gfx::kHeight;
constexpr int kFooterH = 52;
constexpr int kContentH = kH - kFooterH;
constexpr int kRailW = 104;
constexpr int kSideX = kRailW;
constexpr int kSideW = 328;
constexpr int kMainX = kSideX + kSideW;
constexpr int kRightW = 352;
constexpr int kHeaderH = 68;
constexpr int kComposerH = 112;

// ---------------------------------------------------------------- state
enum class Zone
{
    Rail,
    Sidebar,
    Main
};

enum class Overlay
{
    None,
    Keyboard,
    Actions,
    Voice,
    Settings,
    Pins,
    Call // the full-screen call
};

enum class KeyMode
{
    Message,
    Edit,
    Token,
    VoiceIds,
    Email,
    Password,
    Mfa
};

enum class HomeMode
{
    Friends,
    Dm
};

enum class Button
{
    Cross,
    Circle,
    Square,
    Triangle,
    Options,
    L1,
    R1,
    L2,
    R2,
    R3,
    Touch,
    Dpad,
    RStick
};

struct ShownToast
{
    Toast toast;
    unsigned long long until = 0;
};

struct Ui
{
    Clock clock;
    bool demo = false;
    Zone zone = Zone::Rail;
    Overlay overlay = Overlay::None;
    int rail_index = 0;
    int rail_first = 0;
    std::string guild;
    HomeMode home = HomeMode::Friends;
    std::string channel;
    bool channel_dm = false;
    int side_index = 0;
    int side_scroll = 0;
    std::set<std::string> collapsed;
    std::map<std::string, std::string> last_channel;
    std::map<std::string, std::string> drafts;
    std::string sel_msg;
    float scroll = 0.0f;
    float scroll_target = 0.0f;
    bool show_right = true;
    int friend_tab = 0;
    int friend_index = 0;

    KeyMode key_mode = KeyMode::Message;
    std::string key_text;
    int key_layer = 0;
    bool key_shift = false;
    int key_row = 1;
    int key_col = 0;
    int key_field = 0;
    std::string ids[3];
    std::string reply_to;
    std::string reply_name;
    std::string edit_id;
    unsigned long long last_typing = 0;

    int action_index = 0;
    int emoji_index = 0;
    std::string action_msg;
    bool confirm_delete = false;
    int voice_index = 0;
    int settings_index = 0;
    bool confirm_logout = false;
    int pin_index = 0;

    int login_choice = 0;
    bool login_flow = false;
    bool login_password = false; // the running login is the e-mail one
    std::string login_email;

    int call_row = 1; // 0: the people, 1: the buttons
    int call_tile = 0;
    int call_control = 0;
    unsigned long long call_opened = 0;
    bool show_auth_log = false; // the full login trace over the login screen
    int auth_log_scroll = 0;    // lines scrolled up from the newest

    std::vector<ShownToast> toasts;
    std::string notice;
    Col notice_color = kAmber;
    unsigned long long notice_until = 0;
    std::string acked_message;
    unsigned long long last_poll = 0;
    unsigned long long started = 0;
    unsigned long long now = 0;
    long long unix_now = 0;
    std::vector<std::uint32_t> login_background;
};

Ui g;

const char *const kQuickEmoji[] = {"\xF0\x9F\x91\x8D", "\xE2\x9D\xA4\xEF\xB8\x8F", "\xF0\x9F\x98\x82",
                                   "\xF0\x9F\x98\xAE", "\xF0\x9F\x98\xA2", "\xF0\x9F\x94\xA5",
                                   "\xF0\x9F\x8E\x89", "\xF0\x9F\x91\x80"};
constexpr int kQuickEmojiCount = 8;

// ---------------------------------------------------------------- helpers
unsigned hash_of(const std::string &value)
{
    unsigned h = 2166136261u;
    for (unsigned char c : value)
    {
        h = (h ^ c) * 16777619u;
    }
    return h;
}

void notice(const std::string &text, Col color = kAmber)
{
    g.notice = text;
    g.notice_color = color;
    g.notice_until = g.now + 3500;
}

std::string first_letters(const std::string &name, std::size_t count)
{
    std::string out;
    bool start = true;
    std::size_t taken = 0;
    std::size_t index = 0;
    while (index < name.size() && taken < count)
    {
        const std::size_t at = index;
        const std::uint32_t cp = next_codepoint(name, index);
        if (cp == ' ' || cp == '-' || cp == '_')
        {
            start = true;
            continue;
        }
        if (start)
        {
            std::string piece = name.substr(at, index - at);
            if (piece.size() == 1)
            {
                piece[0] = static_cast<char>(std::toupper(static_cast<unsigned char>(piece[0])));
            }
            out += piece;
            ++taken;
            start = false;
        }
    }
    return out.empty() ? "?" : out;
}

long long days_from_civil(long long y, unsigned m, unsigned d)
{
    y -= m <= 2;
    const long long era = (y >= 0 ? y : y - 399) / 400;
    const unsigned yoe = static_cast<unsigned>(y - era * 400);
    const unsigned doy = (153 * (m + (m > 2 ? -3 : 9)) + 2) / 5 + d - 1;
    const unsigned doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    return era * 146097 + static_cast<long long>(doe) - 719468;
}

void civil_from_days(long long z, int &y, unsigned &m, unsigned &d)
{
    z += 719468;
    const long long era = (z >= 0 ? z : z - 146096) / 146097;
    const unsigned doe = static_cast<unsigned>(z - era * 146097);
    const unsigned yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    const unsigned doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    const unsigned mp = (5 * doy + 2) / 153;
    d = doy - (153 * mp + 2) / 5 + 1;
    m = mp < 10 ? mp + 3 : mp - 9;
    y = static_cast<int>(static_cast<long long>(yoe) + era * 400 + (m <= 2));
}

long long parse_iso(const std::string &text)
{
    if (text.size() < 19)
    {
        return 0;
    }
    const auto num = [&](std::size_t at, std::size_t len) { return std::atoi(text.substr(at, len).c_str()); };
    const long long days = days_from_civil(num(0, 4), static_cast<unsigned>(num(5, 2)), static_cast<unsigned>(num(8, 2)));
    return days * 86400 + num(11, 2) * 3600 + num(14, 2) * 60 + num(17, 2);
}

std::string clock_text(long long local_seconds)
{
    long long day_seconds = local_seconds % 86400;
    if (day_seconds < 0)
        day_seconds += 86400;
    const int hour = static_cast<int>(day_seconds / 3600);
    const int minute = static_cast<int>(day_seconds / 60 % 60);
    char buffer[32];
    if (g.clock.h24)
    {
        std::snprintf(buffer, sizeof buffer, "%02d:%02d", hour, minute);
    }
    else
    {
        std::snprintf(buffer, sizeof buffer, "%d:%02d %s", hour % 12 == 0 ? 12 : hour % 12, minute,
                      hour < 12 ? "AM" : "PM");
    }
    return buffer;
}

std::string time_label(const std::string &iso, bool short_form)
{
    const long long utc = parse_iso(iso);
    if (utc == 0)
    {
        return {};
    }
    const long long offset = static_cast<long long>(g.clock.offset_minutes) * 60;
    const long long local = utc + offset;
    if (short_form)
    {
        return clock_text(local);
    }
    const long long day = (local - (local % 86400 + 86400) % 86400) / 86400;
    const long long now_local = g.unix_now + offset;
    const long long today = (now_local - (now_local % 86400 + 86400) % 86400) / 86400;
    if (day == today)
        return "Today at " + clock_text(local);
    if (day == today - 1)
        return "Yesterday at " + clock_text(local);
    static const char *months[] = {"Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"};
    int y = 0;
    unsigned m = 1;
    unsigned d = 1;
    civil_from_days(day, y, m, d);
    char buffer[48];
    std::snprintf(buffer, sizeof buffer, "%u %s %d, ", d, months[(m + 11) % 12], y);
    return buffer + clock_text(local);
}

std::string status_label(const std::string &status)
{
    if (status == "online")
        return "Online";
    if (status == "idle")
        return "Idle";
    if (status == "dnd")
        return "Do Not Disturb";
    if (status == "invisible")
        return "Invisible";
    return "Offline";
}

bool is_online(const std::string &status)
{
    return status == "online" || status == "idle" || status == "dnd";
}

// ---------------------------------------------------------------- drawing kit
void status_dot(Surface &s, float cx, float cy, float r, const std::string &status, Col bg)
{
    s.circle(cx, cy, r + 3.0f, bg);
    if (status == "online")
    {
        s.circle(cx, cy, r, kGreen);
    }
    else if (status == "idle")
    {
        s.circle(cx, cy, r, kAmber);
        s.circle(cx - r * 0.45f, cy - r * 0.45f, r * 0.62f, bg);
    }
    else if (status == "dnd")
    {
        s.circle(cx, cy, r, kRed);
        s.fill(static_cast<int>(cx - r * 0.55f), static_cast<int>(cy - 1.5f), static_cast<int>(r * 1.1f), 3, bg);
    }
    else
    {
        s.ring(cx, cy, r, r * 0.42f, kFaint);
    }
}

void avatar(Surface &s, Client &c, int x, int y, int size, const std::string &kind, const std::string &id,
            const std::string &hash, const std::string &name)
{
    ImageRef picture = g.demo ? ImageRef{} : c.image(kind, id, hash);
    if (picture)
    {
        s.image(*picture, x, y, size, size, Mask::Circle);
        return;
    }
    const Col color = kAvatarColors[hash_of(id.empty() ? name : id) % 8];
    s.circle(x + size / 2.0f, y + size / 2.0f, size / 2.0f, color);
    const Font font = size >= 80 ? Font::Heading : size >= 40 ? Font::BodyBold : Font::Small;
    const std::string initial = first_letters(name, 1);
    s.text_center(x + size / 2, y + (size - line_height(font)) / 2, initial, font, kWhite);
}

void logo(Surface &s, int x, int y, int size)
{
    s.rrect(x, y, size, size, size * 3 / 10, kAccent);
    // A diagonal sheen from accent to cyan.
    for (int row = 0; row < size; ++row)
    {
        s.push_clip({x, y + row, size, 1});
        s.rrect(x, y, size, size, size * 3 / 10, kAccent2, row * 150 / size);
        s.pop_clip();
    }
    // A speech bubble with a voice wave.
    const float cx = x + size / 2.0f;
    const float cy = y + size / 2.0f - size * 0.04f;
    const float r = size * 0.27f;
    s.circle(cx, cy, r, kWhite);
    s.line(cx - r * 0.55f, cy + r * 0.7f, cx - r * 0.95f, cy + r * 1.25f, size * 0.09f, kWhite);
    const float bar = size * 0.055f;
    s.line(cx - r * 0.45f, cy - r * 0.15f, cx - r * 0.45f, cy + r * 0.15f, bar, kAccent);
    s.line(cx, cy - r * 0.42f, cx, cy + r * 0.42f, bar, kAccent);
    s.line(cx + r * 0.45f, cy - r * 0.25f, cx + r * 0.45f, cy + r * 0.25f, bar, kAccent);
}

void icon_hash(Surface &s, int x, int y, int size, Col color)
{
    const float t = std::max(2.0f, size / 10.0f);
    const float a = static_cast<float>(size);
    s.line(x + a * 0.38f, y + a * 0.12f, x + a * 0.28f, y + a * 0.88f, t, color);
    s.line(x + a * 0.72f, y + a * 0.12f, x + a * 0.62f, y + a * 0.88f, t, color);
    s.line(x + a * 0.12f, y + a * 0.36f, x + a * 0.9f, y + a * 0.36f, t, color);
    s.line(x + a * 0.08f, y + a * 0.64f, x + a * 0.86f, y + a * 0.64f, t, color);
}

void icon_speaker(Surface &s, int x, int y, int size, Col color)
{
    const float a = static_cast<float>(size);
    const float t = std::max(2.0f, a / 10.0f);
    s.rrect(x + static_cast<int>(a * 0.1f), y + static_cast<int>(a * 0.36f), static_cast<int>(a * 0.2f),
            static_cast<int>(a * 0.3f), 2, color);
    s.line(x + a * 0.28f, y + a * 0.4f, x + a * 0.55f, y + a * 0.16f, t, color);
    s.line(x + a * 0.28f, y + a * 0.6f, x + a * 0.55f, y + a * 0.84f, t, color);
    s.line(x + a * 0.55f, y + a * 0.16f, x + a * 0.55f, y + a * 0.84f, t, color);
    s.push_clip({x + static_cast<int>(a * 0.62f), y, size, size});
    s.ring(x + a * 0.55f, y + a * 0.5f, a * 0.22f, t * 0.8f, color);
    s.ring(x + a * 0.55f, y + a * 0.5f, a * 0.4f, t * 0.8f, color);
    s.pop_clip();
}

void icon_people(Surface &s, int x, int y, int size, Col color)
{
    const float a = static_cast<float>(size);
    s.circle(x + a * 0.38f, y + a * 0.32f, a * 0.17f, color);
    s.push_clip({x, y, size, static_cast<int>(a * 0.9f)});
    s.circle(x + a * 0.38f, y + a * 0.95f, a * 0.34f, color);
    s.pop_clip();
    s.circle(x + a * 0.72f, y + a * 0.36f, a * 0.13f, color, 170);
    s.push_clip({x + static_cast<int>(a * 0.62f), y, size, static_cast<int>(a * 0.9f)});
    s.circle(x + a * 0.74f, y + a * 0.92f, a * 0.26f, color, 170);
    s.pop_clip();
}

void icon_gear(Surface &s, int x, int y, int size, Col color, Col bg)
{
    const float a = static_cast<float>(size);
    const float cx = x + a / 2;
    const float cy = y + a / 2;
    for (int i = 0; i < 8; ++i)
    {
        const float angle = static_cast<float>(i) * 3.14159265f / 4.0f;
        s.line(cx, cy, cx + std::cos(angle) * a * 0.44f, cy + std::sin(angle) * a * 0.44f, a * 0.16f, color);
    }
    s.circle(cx, cy, a * 0.33f, color);
    s.circle(cx, cy, a * 0.14f, bg);
}

void icon_plus(Surface &s, float cx, float cy, float size, float thickness, Col color)
{
    s.line(cx - size / 2, cy, cx + size / 2, cy, thickness, color);
    s.line(cx, cy - size / 2, cx, cy + size / 2, thickness, color);
}

void icon_mic(Surface &s, int x, int y, int size, Col color, bool off)
{
    const float a = static_cast<float>(size);
    const float t = std::max(2.0f, a / 11.0f);
    s.rrect(x + static_cast<int>(a * 0.36f), y + static_cast<int>(a * 0.08f), static_cast<int>(a * 0.28f),
            static_cast<int>(a * 0.5f), static_cast<int>(a * 0.14f), color);
    s.push_clip({x, y + static_cast<int>(a * 0.4f), size, size});
    s.ring(x + a * 0.5f, y + a * 0.4f, a * 0.28f, t, color);
    s.pop_clip();
    s.line(x + a * 0.5f, y + a * 0.68f, x + a * 0.5f, y + a * 0.88f, t, color);
    s.line(x + a * 0.34f, y + a * 0.9f, x + a * 0.66f, y + a * 0.9f, t, color);
    if (off)
    {
        s.line(x + a * 0.15f, y + a * 0.12f, x + a * 0.85f, y + a * 0.88f, t * 1.2f, kRed);
    }
}

void icon_headphones(Surface &s, int x, int y, int size, Col color, bool off)
{
    const float a = static_cast<float>(size);
    const float t = std::max(2.0f, a / 10.0f);
    s.push_clip({x, y, size, static_cast<int>(a * 0.58f)});
    s.ring(x + a * 0.5f, y + a * 0.56f, a * 0.38f, t, color);
    s.pop_clip();
    s.rrect(x + static_cast<int>(a * 0.1f), y + static_cast<int>(a * 0.52f), static_cast<int>(a * 0.22f),
            static_cast<int>(a * 0.36f), 4, color);
    s.rrect(x + static_cast<int>(a * 0.68f), y + static_cast<int>(a * 0.52f), static_cast<int>(a * 0.22f),
            static_cast<int>(a * 0.36f), 4, color);
    if (off)
    {
        s.line(x + a * 0.12f, y + a * 0.12f, x + a * 0.88f, y + a * 0.88f, t * 1.2f, kRed);
    }
}

void icon_hangup(Surface &s, int x, int y, int size, Col color)
{
    const float a = static_cast<float>(size);
    s.push_clip({x, y, size, static_cast<int>(a * 0.56f)});
    s.ring(x + a * 0.5f, y + a * 0.72f, a * 0.4f, a * 0.16f, color);
    s.pop_clip();
    s.rrect(x + static_cast<int>(a * 0.06f), y + static_cast<int>(a * 0.46f), static_cast<int>(a * 0.26f),
            static_cast<int>(a * 0.16f), 3, color);
    s.rrect(x + static_cast<int>(a * 0.68f), y + static_cast<int>(a * 0.46f), static_cast<int>(a * 0.26f),
            static_cast<int>(a * 0.16f), 3, color);
}

void icon_chevron(Surface &s, float cx, float cy, float size, bool down, Col color)
{
    const float t = std::max(2.0f, size / 4.0f);
    if (down)
    {
        s.line(cx - size / 2, cy - size / 4, cx, cy + size / 4, t, color);
        s.line(cx, cy + size / 4, cx + size / 2, cy - size / 4, t, color);
    }
    else
    {
        s.line(cx - size / 4, cy - size / 2, cx + size / 4, cy, t, color);
        s.line(cx + size / 4, cy, cx - size / 4, cy + size / 2, t, color);
    }
}

void icon_qr(Surface &s, int x, int y, int size, Col color)
{
    const int cell = size / 7;
    const int corners[3][2] = {{0, 0}, {4, 0}, {0, 4}};
    for (const auto &corner : corners)
    {
        s.rrect_outline(x + corner[0] * cell, y + corner[1] * cell, cell * 3, cell * 3, 3, std::max(2, cell / 2), color);
        s.fill(x + corner[0] * cell + cell, y + corner[1] * cell + cell, cell, cell, color);
    }
    s.fill(x + 4 * cell, y + 4 * cell, cell, cell, color);
    s.fill(x + 6 * cell, y + 5 * cell, cell, cell * 2, color);
    s.fill(x + 5 * cell, y + 6 * cell, cell, cell, color);
}

void icon_key(Surface &s, int x, int y, int size, Col color, Col bg)
{
    const float a = static_cast<float>(size);
    s.circle(x + a * 0.3f, y + a * 0.5f, a * 0.24f, color);
    s.circle(x + a * 0.3f, y + a * 0.5f, a * 0.1f, bg);
    s.line(x + a * 0.5f, y + a * 0.5f, x + a * 0.92f, y + a * 0.5f, a * 0.12f, color);
    s.line(x + a * 0.8f, y + a * 0.5f, x + a * 0.8f, y + a * 0.7f, a * 0.12f, color);
    s.line(x + a * 0.66f, y + a * 0.5f, x + a * 0.66f, y + a * 0.64f, a * 0.12f, color);
}

void icon_eye(Surface &s, int x, int y, int size, Col color, Col bg)
{
    const float a = static_cast<float>(size);
    s.push_clip({x, y + static_cast<int>(a * 0.2f), size, static_cast<int>(a * 0.6f)});
    s.circle(x + a * 0.5f, y + a * 0.5f, a * 0.46f, color);
    s.pop_clip();
    s.circle(x + a * 0.5f, y + a * 0.5f, a * 0.2f, bg);
    s.circle(x + a * 0.5f, y + a * 0.5f, a * 0.11f, color);
}

void icon_pin(Surface &s, int x, int y, int size, Col color)
{
    const float a = static_cast<float>(size);
    s.circle(x + a * 0.58f, y + a * 0.36f, a * 0.24f, color);
    s.line(x + a * 0.46f, y + a * 0.52f, x + a * 0.16f, y + a * 0.86f, a * 0.1f, color);
}

void icon_reply(Surface &s, int x, int y, int size, Col color)
{
    const float a = static_cast<float>(size);
    const float t = std::max(2.0f, a / 9.0f);
    s.line(x + a * 0.15f, y + a * 0.45f, x + a * 0.45f, y + a * 0.18f, t, color);
    s.line(x + a * 0.15f, y + a * 0.45f, x + a * 0.45f, y + a * 0.72f, t, color);
    s.line(x + a * 0.15f, y + a * 0.45f, x + a * 0.7f, y + a * 0.45f, t, color);
    s.push_clip({x + static_cast<int>(a * 0.68f), y, size, size});
    s.ring(x + a * 0.68f, y + a * 0.68f, a * 0.23f + t / 2, t, color);
    s.pop_clip();
}

void icon_pencil(Surface &s, int x, int y, int size, Col color)
{
    const float a = static_cast<float>(size);
    s.line(x + a * 0.22f, y + a * 0.78f, x + a * 0.76f, y + a * 0.24f, a * 0.2f, color);
    s.line(x + a * 0.12f, y + a * 0.88f, x + a * 0.2f, y + a * 0.8f, a * 0.12f, color);
}

void icon_trash(Surface &s, int x, int y, int size, Col color)
{
    const float a = static_cast<float>(size);
    s.rrect(x + static_cast<int>(a * 0.22f), y + static_cast<int>(a * 0.3f), static_cast<int>(a * 0.56f),
            static_cast<int>(a * 0.6f), 4, color);
    s.fill(x + static_cast<int>(a * 0.14f), y + static_cast<int>(a * 0.16f), static_cast<int>(a * 0.72f),
           static_cast<int>(a * 0.08f), color);
    s.fill(x + static_cast<int>(a * 0.38f), y + static_cast<int>(a * 0.08f), static_cast<int>(a * 0.24f),
           static_cast<int>(a * 0.1f), color);
}

void icon_clip(Surface &s, int x, int y, int size, Col color)
{
    const float a = static_cast<float>(size);
    s.rrect_outline(x + static_cast<int>(a * 0.3f), y + static_cast<int>(a * 0.1f), static_cast<int>(a * 0.4f),
                    static_cast<int>(a * 0.8f), static_cast<int>(a * 0.2f), std::max(2, size / 10), color);
    s.line(x + a * 0.5f, y + a * 0.3f, x + a * 0.5f, y + a * 0.62f, std::max(2.0f, a / 10), color);
}

void icon_signal(Surface &s, int x, int y, int size, Col color)
{
    const float a = static_cast<float>(size);
    for (int i = 0; i < 3; ++i)
    {
        const int h = static_cast<int>(a * (0.3f + 0.25f * i));
        s.rrect(x + static_cast<int>(a * (0.1f + 0.3f * i)), y + size - h, static_cast<int>(a * 0.2f), h, 2, color);
    }
}

void icon_screen(Surface &s, int x, int y, int size, Col color)
{
    const float f = static_cast<float>(size);
    s.rrect_outline(x, y + static_cast<int>(f * 0.12f), size, static_cast<int>(f * 0.62f), 5, 3, color);
    s.fill(x + static_cast<int>(f * 0.44f), y + static_cast<int>(f * 0.74f), static_cast<int>(f * 0.12f) + 1,
           static_cast<int>(f * 0.12f), color);
    s.fill(x + static_cast<int>(f * 0.26f), y + static_cast<int>(f * 0.86f), static_cast<int>(f * 0.48f), 3, color);
    const float cx = x + f * 0.5f;
    s.line(cx, y + f * 0.6f, cx, y + f * 0.26f, 3.0f, color);
    s.line(cx, y + f * 0.24f, cx - f * 0.13f, y + f * 0.37f, 3.0f, color);
    s.line(cx, y + f * 0.24f, cx + f * 0.13f, y + f * 0.37f, 3.0f, color);
}

void icon_mail(Surface &s, int x, int y, int size, Col color)
{
    const float f = static_cast<float>(size);
    s.rrect_outline(x, y + static_cast<int>(f * 0.18f), size, static_cast<int>(f * 0.64f), 5, 3, color);
    s.line(x + 4.0f, y + f * 0.24f, x + f * 0.5f, y + f * 0.56f, 3.0f, color);
    s.line(x + f - 4.0f, y + f * 0.24f, x + f * 0.5f, y + f * 0.56f, 3.0f, color);
}

void button_glyph(Surface &s, int x, int y, Button button)
{
    constexpr int size = 30;
    const float cx = x + size / 2.0f;
    const float cy = y + size / 2.0f;
    switch (button)
    {
    case Button::Cross:
    case Button::Circle:
    case Button::Square:
    case Button::Triangle:
        s.circle(cx, cy, size / 2.0f, kBg4);
        break;
    default:
        break;
    }
    switch (button)
    {
    case Button::Cross:
        s.line(cx - 6, cy - 6, cx + 6, cy + 6, 2.6f, 0x8FB4FF);
        s.line(cx + 6, cy - 6, cx - 6, cy + 6, 2.6f, 0x8FB4FF);
        break;
    case Button::Circle:
        s.ring(cx, cy, 7.5f, 2.6f, 0xFF7A85);
        break;
    case Button::Square:
        s.rrect_outline(static_cast<int>(cx - 7), static_cast<int>(cy - 7), 14, 14, 2, 2, 0xF7A6E0);
        break;
    case Button::Triangle:
        s.line(cx, cy - 7, cx + 7.5f, cy + 6, 2.4f, 0x5BE7C4);
        s.line(cx + 7.5f, cy + 6, cx - 7.5f, cy + 6, 2.4f, 0x5BE7C4);
        s.line(cx - 7.5f, cy + 6, cx, cy - 7, 2.4f, 0x5BE7C4);
        break;
    default:
    {
        const char *label = button == Button::Options ? "\xE2\x89\xA1" : button == Button::L1 ? "L1"
                            : button == Button::R1      ? "R1"
                            : button == Button::L2      ? "L2"
                            : button == Button::R2      ? "R2"
                            : button == Button::R3      ? "R3"
                            : button == Button::Touch   ? "TP"
                            : button == Button::RStick  ? "R"
                                                        : "";
        if (button == Button::Options)
        {
            s.rrect(x, y + 3, 40, size - 6, 8, kBg4);
            for (int i = 0; i < 3; ++i)
                s.fill(x + 12, y + 9 + i * 5, 16, 2, kText);
            break;
        }
        if (button == Button::Dpad)
        {
            s.rrect(x + 10, y + 1, 10, 28, 3, kBg4);
            s.rrect(x + 1, y + 10, 28, 10, 3, kBg4);
            s.fill(x + 13, y + 4, 4, 5, kText);
            s.fill(x + 13, y + 21, 4, 5, kText);
            break;
        }
        const int w = measure(label, Font::Small) + 18;
        s.rrect(x, y + 2, w, size - 4, 8, kBg4);
        s.text(x + 9, y + 4, label, Font::Small, kText);
        break;
    }
    }
}

int glyph_width(Button button)
{
    switch (button)
    {
    case Button::Options:
        return 40;
    case Button::L1:
    case Button::R1:
    case Button::L2:
    case Button::R2:
    case Button::R3:
    case Button::Touch:
        return measure("R2", Font::Small) + 18;
    case Button::RStick:
        return measure("R", Font::Small) + 18;
    default:
        return 30;
    }
}

using Hints = std::vector<std::pair<Button, std::string>>;

void draw_hints(Surface &s, const Hints &hints, int right, int y)
{
    int x = right;
    for (auto it = hints.rbegin(); it != hints.rend(); ++it)
    {
        if (it->second.empty())
        {
            // A glyph that shares the next one's label, as in "L1 R1 Switch".
            x -= glyph_width(it->first) - 22;
            button_glyph(s, x, y, it->first);
            x -= 28;
            continue;
        }
        const int label = measure(it->second, Font::Small);
        x -= label;
        s.text(x, y + 5, it->second, Font::Small, kMuted);
        x -= glyph_width(it->first) + 8;
        button_glyph(s, x, y, it->first);
        x -= 28;
    }
}

void badge(Surface &s, int right, int cy, int count, Col bg)
{
    const std::string text = count > 99 ? "99+" : std::to_string(count);
    const int w = std::max(22, measure(text, Font::Small) + 12);
    s.rrect(right - w, cy - 11, w, 22, 11, kRed);
    s.text_center(right - w / 2, cy - 11 + 1, text, Font::Small, kWhite);
    (void)bg;
}

void card(Surface &s, int x, int y, int w, int h, int radius, Col color)
{
    s.shadow(x, y + 6, w, h, radius, 28, 120);
    s.rrect(x, y, w, h, radius, color);
}

// The top rows of a rounded card, shaded from top to bottom.
void card_gradient(Surface &s, int x, int y, int w, int h, int radius, int rows, Col top, Col bottom)
{
    for (int row = 0; row < rows; ++row)
    {
        s.push_clip({x, y + row, w, 1});
        s.rrect(x, y, w, h, radius, mix(top, bottom, row * 255 / std::max(1, rows - 1)));
        s.pop_clip();
    }
}

void focus_ring(Surface &s, int x, int y, int w, int h, int radius)
{
    s.rrect_outline(x - 3, y - 3, w + 6, h + 6, radius + 3, 3, kAccent);
}

// A line of message text with @mentions set off.
void rich_line(Surface &s, int x, int y, const std::string &line, Col color)
{
    std::size_t start = 0;
    while (start < line.size())
    {
        std::size_t end = line.find(' ', start);
        if (end == std::string::npos)
            end = line.size();
        const std::string word = line.substr(start, end - start);
        const bool mention = word.size() > 1 && word[0] == '@';
        if (mention)
        {
            const int w = measure(word, Font::Body);
            s.rrect(x - 2, y, w + 4, line_height(Font::Body), 5, kAccent, 60);
            s.text(x, y, word, Font::Body, kAccentSoft);
        }
        else
        {
            s.text(x, y, word, Font::Body, color);
        }
        x += measure(word, Font::Body);
        if (end < line.size())
            x += measure(" ", Font::Body);
        start = end + 1;
    }
}

// ---------------------------------------------------------------- model helpers
const Guild *find_guild(const State &st, const std::string &id)
{
    for (const Guild &guild : st.guilds)
        if (guild.id == id)
            return &guild;
    return nullptr;
}

const Channel *find_channel(const State &st, const std::string &id)
{
    for (const Channel &channel : st.channels)
        if (channel.id == id)
            return &channel;
    return nullptr;
}

const DirectMessage *find_dm(const State &st, const std::string &id)
{
    for (const DirectMessage &dm : st.dms)
        if (dm.id == id)
            return &dm;
    return nullptr;
}

const ChatMessage *find_message(const State &st, const std::string &id)
{
    for (const ChatMessage &message : st.messages)
        if (message.id == id)
            return &message;
    return nullptr;
}

int message_index(const State &st, const std::string &id)
{
    for (std::size_t i = 0; i < st.messages.size(); ++i)
        if (st.messages[i].id == id)
            return static_cast<int>(i);
    return -1;
}

bool in_call(const State &st)
{
    return st.call_state != "idle";
}

void toggle_mute(Client &c, const State &st);

// Opens the full-screen call; Circle goes back to the chats and the call
// goes on, Triangle leaves it.
void open_call()
{
    g.overlay = Overlay::Call;
    g.call_row = 1;
    g.call_control = 0;
    g.call_tile = 0;
    g.call_opened = g.now;
}

// The preview has no voice service: its calls are pretend, kept here.
void demo_call(Client &c, unsigned long long guild, unsigned long long channel, const std::string &name)
{
    State &st = c.mutable_state();
    st.call_state = "connected";
    st.call_guild = guild;
    st.call_channel = channel;
    st.call_channel_name = name;
    st.call_since = static_cast<unsigned long long>(g.unix_now);
    st.voice_engine = "discord";
    open_call();
}

std::string channel_title(const State &st)
{
    if (g.channel.empty())
        return {};
    if (g.channel_dm)
    {
        const DirectMessage *dm = find_dm(st, g.channel);
        return dm ? dm->name : "Direct message";
    }
    const Channel *channel = find_channel(st, g.channel);
    return channel ? channel->name : "channel";
}

int main_width()
{
    return kW - kMainX - (g.show_right ? kRightW : 0);
}

int rail_count(const State &st)
{
    return static_cast<int>(st.guilds.size()) + 2; // home, servers, settings
}

// Sidebar rows
enum class RowKind
{
    Friends,
    Label,
    Dm,
    Category,
    Channel,
    VoiceMember
};

struct Row
{
    RowKind kind;
    int index;
    int height;
    bool selectable;
};

std::vector<Row> sidebar_rows(const State &st)
{
    std::vector<Row> rows;
    if (g.guild.empty())
    {
        rows.push_back({RowKind::Friends, 0, 52, true});
        rows.push_back({RowKind::Label, 0, 40, false});
        for (std::size_t i = 0; i < st.dms.size(); ++i)
            rows.push_back({RowKind::Dm, static_cast<int>(i), 56, true});
        return rows;
    }
    // Channels come sorted: those without a category first, then each category and its channels.
    std::string category;
    for (std::size_t i = 0; i < st.channels.size(); ++i)
    {
        const Channel &channel = st.channels[i];
        if (channel.kind == ChannelKind::Category)
        {
            category = channel.id;
            rows.push_back({RowKind::Category, static_cast<int>(i), 44, true});
            continue;
        }
        const bool collapsed = !channel.parent.empty() && g.collapsed.count(channel.parent) != 0;
        if (collapsed && channel.id != g.channel && !channel.unread)
            continue;
        rows.push_back({RowKind::Channel, static_cast<int>(i), 40, true});
        if (channel.voice() && !collapsed)
        {
            for (std::size_t m = 0; m < st.voice_members.size(); ++m)
            {
                if (st.voice_members[m].channel == channel.id)
                    rows.push_back({RowKind::VoiceMember, static_cast<int>(m), 32, false});
            }
        }
    }
    return rows;
}

void clamp_side_index(const std::vector<Row> &rows)
{
    if (rows.empty())
    {
        g.side_index = 0;
        return;
    }
    g.side_index = std::clamp(g.side_index, 0, static_cast<int>(rows.size()) - 1);
    if (!rows[static_cast<std::size_t>(g.side_index)].selectable)
    {
        for (std::size_t i = static_cast<std::size_t>(g.side_index); i < rows.size(); ++i)
        {
            if (rows[i].selectable)
            {
                g.side_index = static_cast<int>(i);
                return;
            }
        }
    }
}

// ---------------------------------------------------------------- actions
void open_channel(Client &c, const std::string &id, bool dm)
{
    if (id.empty())
        return;
    g.channel = id;
    g.channel_dm = dm;
    g.sel_msg.clear();
    g.scroll = g.scroll_target = 0.0f;
    g.acked_message.clear();
    g.last_poll = g.now;
    if (dm)
        g.home = HomeMode::Dm;
    else
        g.last_channel[g.guild] = id;
    if (!g.demo)
    {
        c.request_messages(id);
        c.focus(g.guild, id);
    }
}

void select_home(Client &c)
{
    g.guild.clear();
    g.rail_index = 0;
    g.side_index = 0;
    g.side_scroll = 0;
    if (!g.demo)
    {
        c.request_dms();
        c.request_friends();
    }
    if (g.channel_dm && !g.channel.empty())
        return;
    g.channel.clear();
    g.home = HomeMode::Friends;
}

void select_guild(Client &c, const State &st, int index)
{
    if (index < 0 || static_cast<std::size_t>(index) >= st.guilds.size())
        return;
    const std::string id = st.guilds[static_cast<std::size_t>(index)].id;
    g.rail_index = index + 1;
    if (g.guild == id)
        return;
    g.guild = id;
    g.channel.clear();
    g.channel_dm = false;
    g.side_index = 0;
    g.side_scroll = 0;
    if (!g.demo)
    {
        c.request_channels(id);
        c.focus(id, "");
    }
}

void activate_rail(Client &c, const State &st, int index)
{
    if (index <= 0)
    {
        select_home(c);
        g.zone = Zone::Sidebar;
    }
    else if (index >= rail_count(st) - 1)
    {
        g.overlay = Overlay::Settings;
        g.settings_index = 0;
        g.confirm_logout = false;
    }
    else
    {
        select_guild(c, st, index - 1);
        g.zone = Zone::Sidebar;
    }
}

void open_keyboard(KeyMode mode)
{
    g.overlay = Overlay::Keyboard;
    g.key_mode = mode;
    g.key_layer = 0;
    g.key_shift = mode == KeyMode::Message || mode == KeyMode::Edit;
    g.key_row = 1;
    g.key_col = 0;
    if (mode == KeyMode::Message)
        g.key_text = g.drafts[g.channel];
    if (mode == KeyMode::Token || mode == KeyMode::Password || mode == KeyMode::Mfa)
        g.key_text.clear();
    if (mode == KeyMode::Email)
        g.key_text = g.login_email;
    if (!g.key_text.empty())
        g.key_shift = false;
}

void join_voice(Client &c, const Channel &channel)
{
    const unsigned long long guild = std::strtoull(g.guild.c_str(), nullptr, 10);
    const unsigned long long id = std::strtoull(channel.id.c_str(), nullptr, 10);
    const State &st = c.state();
    if (st.call_channel == id && in_call(st))
    {
        open_call();
        return;
    }
    if (guild == 0 || id == 0)
    {
        notice("That voice channel has no valid id");
        return;
    }
    if (g.demo)
    {
        demo_call(c, guild, id, channel.name);
        return;
    }
    c.join(guild, id, channel.name);
    notice("Joining " + channel.name + "\xE2\x80\xA6", kGreen);
    open_call();
}

// Triangle in a direct message: calls the people in it.
void start_dm_call(Client &c, const State &st)
{
    const DirectMessage *dm = find_dm(st, g.channel);
    const unsigned long long id = std::strtoull(g.channel.c_str(), nullptr, 10);
    if (!dm || id == 0)
        return;
    if (in_call(st) && st.call_channel == id)
    {
        open_call();
        return;
    }
    if (g.demo)
    {
        demo_call(c, 0, id, dm->name);
        return;
    }
    c.join(0, id, dm->name);
    notice("Calling " + dm->name + "\xE2\x80\xA6", kGreen);
    open_call();
}

// ---------------------------------------------------------------- keyboard
const char *const kLower[4][11] = {
    {"1", "2", "3", "4", "5", "6", "7", "8", "9", "0", "-"},
    {"q", "w", "e", "r", "t", "z", "u", "i", "o", "p", "\xC3\xBC"},
    {"a", "s", "d", "f", "g", "h", "j", "k", "l", "\xC3\xB6", "\xC3\xA4"},
    {"y", "x", "c", "v", "b", "n", "m", ",", ".", "?", "!"}};
const char *const kUpper[4][11] = {
    {"1", "2", "3", "4", "5", "6", "7", "8", "9", "0", "_"},
    {"Q", "W", "E", "R", "T", "Z", "U", "I", "O", "P", "\xC3\x9C"},
    {"A", "S", "D", "F", "G", "H", "J", "K", "L", "\xC3\x96", "\xC3\x84"},
    {"Y", "X", "C", "V", "B", "N", "M", ";", ":", "'", "\""}};
const char *const kSymbols[4][11] = {
    {"1", "2", "3", "4", "5", "6", "7", "8", "9", "0", "="},
    {"@", "#", "$", "%", "&", "*", "(", ")", "[", "]", "/"},
    {"~", "_", "+", ":", ";", "\"", "'", "<", ">", "{", "}"},
    {"\xC3\x9F", "\xE2\x82\xAC", "^", "`", "|", "\\", "-", ",", ".", "?", "!"}};
const char *const kActions[5] = {"Shift", "&123", "Space", "Delete", "Send"};
constexpr int kActionKeyW[5] = {200, 200, 560, 200, 260};

const char *key_at(int row, int col)
{
    if (g.key_layer == 1)
        return kSymbols[row][col];
    return g.key_shift ? kUpper[row][col] : kLower[row][col];
}

std::string &key_target()
{
    if (g.key_mode == KeyMode::VoiceIds)
        return g.ids[g.key_field];
    return g.key_text;
}

void key_type(const std::string &piece)
{
    std::string &target = key_target();
    if (g.key_mode == KeyMode::VoiceIds)
    {
        if (g.key_field < 2 && !(piece.size() == 1 && std::isdigit(static_cast<unsigned char>(piece[0]))))
            return;
        if (target.size() >= 40)
            return;
    }
    if (g.key_mode == KeyMode::Token && (piece == " " || target.size() >= 4096))
        return;
    if (g.key_mode == KeyMode::Email && (piece == " " || target.size() >= 320))
        return;
    if (g.key_mode == KeyMode::Password && target.size() >= 128)
        return;
    if (g.key_mode == KeyMode::Mfa && (piece == " " || target.size() >= 12))
        return;
    if ((g.key_mode == KeyMode::Message || g.key_mode == KeyMode::Edit) && target.size() + piece.size() > 2000)
        return;
    target += piece;
    // One capital after the start of a sentence, as phone keyboards do.
    if (g.key_layer == 0 && g.key_shift && g.key_mode != KeyMode::Token && piece != " ")
        g.key_shift = false;
}

void key_backspace()
{
    std::string &target = key_target();
    if (target.empty())
        return;
    std::size_t cut = target.size() - 1;
    while (cut > 0 && (static_cast<unsigned char>(target[cut]) & 0xc0) == 0x80)
        --cut;
    std::fill(target.begin() + static_cast<long>(cut), target.end(), '\0');
    target.erase(cut);
}

const char *submit_label()
{
    switch (g.key_mode)
    {
    case KeyMode::Token:
        return "Link";
    case KeyMode::VoiceIds:
        return "Join";
    case KeyMode::Edit:
        return "Save";
    case KeyMode::Email:
        return "Next";
    case KeyMode::Password:
        return "Log in";
    case KeyMode::Mfa:
        return "Confirm";
    case KeyMode::Message:
        break;
    }
    return "Send";
}

void close_keyboard()
{
    if (g.key_mode == KeyMode::Message)
        g.drafts[g.channel] = g.key_text;
    if (g.key_mode == KeyMode::Token || g.key_mode == KeyMode::Password || g.key_mode == KeyMode::Mfa)
        wire::wipe(g.key_text);
    if (g.key_mode == KeyMode::Edit)
    {
        g.key_text.clear();
        g.edit_id.clear();
    }
    g.overlay = Overlay::None;
}

void key_submit(Client &c)
{
    switch (g.key_mode)
    {
    case KeyMode::Message:
    {
        std::string text = g.key_text;
        while (!text.empty() && text.back() == ' ')
            text.pop_back();
        if (text.empty() || g.channel.empty())
        {
            notice("Write something first");
            return;
        }
        if (g.demo)
        {
            ChatMessage message;
            message.id = std::to_string(9000000 + c.state().messages.size());
            message.author_id = c.state().me.id;
            message.author = c.state().me.name;
            message.content = text;
            message.mine = true;
            message.reply_author = g.reply_name;
            char stamp[40];
            long long t = g.unix_now;
            int y;
            unsigned m, d;
            civil_from_days(t / 86400, y, m, d);
            std::snprintf(stamp, sizeof stamp, "%04d-%02u-%02uT%02lld:%02lld:%02lld+00:00", y, m, d, t % 86400 / 3600,
                          t % 3600 / 60, t % 60);
            message.timestamp = stamp;
            c.mutable_state().messages.push_back(message);
            ++c.mutable_state().messages_revision;
        }
        else
        {
            c.send_message(g.channel, text, g.reply_to);
        }
        g.key_text.clear();
        g.drafts.erase(g.channel);
        g.reply_to.clear();
        g.reply_name.clear();
        g.sel_msg.clear();
        g.scroll_target = 0.0f;
        g.overlay = Overlay::None;
        break;
    }
    case KeyMode::Edit:
        if (!g.key_text.empty() && !g.demo)
            c.edit_message(g.channel, g.edit_id, g.key_text);
        g.key_text.clear();
        g.edit_id.clear();
        g.overlay = Overlay::None;
        break;
    case KeyMode::Token:
        if (g.key_text.empty())
        {
            notice("Enter a Discord token");
            return;
        }
        c.link_discord_token(g.key_text);
        wire::wipe(g.key_text);
        g.login_flow = true;
        g.overlay = Overlay::None;
        break;
    case KeyMode::VoiceIds:
    {
        const unsigned long long guild = std::strtoull(g.ids[0].c_str(), nullptr, 10);
        const unsigned long long channel = std::strtoull(g.ids[1].c_str(), nullptr, 10);
        if (guild == 0 || channel == 0)
        {
            notice("Enter a server id and a channel id");
            return;
        }
        c.join(guild, channel, g.ids[2].empty() ? "Voice" : g.ids[2]);
        notice("Join request sent to the voice service", kGreen);
        open_call();
        break;
    }
    case KeyMode::Email:
        if (g.key_text.empty())
        {
            notice("Enter the e-mail address of your Discord account");
            return;
        }
        g.login_email = g.key_text;
        open_keyboard(KeyMode::Password);
        break;
    case KeyMode::Password:
        if (g.key_text.empty())
        {
            notice("Enter your password");
            return;
        }
        c.link_discord_password(g.login_email, g.key_text);
        wire::wipe(g.key_text);
        g.login_flow = true;
        g.login_password = true;
        g.overlay = Overlay::None;
        break;
    case KeyMode::Mfa:
        if (g.key_text.size() < 6)
        {
            notice("Enter the 6-digit code or one of your backup codes");
            return;
        }
        c.send_discord_mfa(g.key_text);
        wire::wipe(g.key_text);
        g.overlay = Overlay::None;
        break;
    }
}

void handle_keyboard(Client &c, const PadState &pad)
{
    if (pad.up && g.key_row > 0)
        --g.key_row;
    if (pad.down && g.key_row < 4)
    {
        ++g.key_row;
        if (g.key_row == 4)
            g.key_col = std::min(4, g.key_col * 5 / 11);
    }
    if (pad.left)
        g.key_col = g.key_row < 4 ? (g.key_col + 10) % 11 : (g.key_col + 4) % 5;
    if (pad.right)
        g.key_col = g.key_row < 4 ? (g.key_col + 1) % 11 : (g.key_col + 1) % 5;
    if (g.key_row < 4)
        g.key_col = std::min(g.key_col, 10);
    if (g.key_mode == KeyMode::VoiceIds && (pad.l1 || pad.r1))
        g.key_field = (g.key_field + (pad.r1 ? 1 : 2)) % 3;
    if (pad.square)
        key_backspace();
    if (pad.triangle)
        key_type(" ");
    if (pad.l2)
        g.key_shift = !g.key_shift;
    if (pad.r2)
        g.key_layer = 1 - g.key_layer;
    if (pad.circle)
    {
        close_keyboard();
        return;
    }
    if (pad.options)
    {
        key_submit(c);
        return;
    }
    if (pad.cross)
    {
        if (g.key_row < 4)
        {
            key_type(key_at(g.key_row, g.key_col));
        }
        else
        {
            switch (g.key_col)
            {
            case 0:
                g.key_shift = !g.key_shift;
                break;
            case 1:
                g.key_layer = 1 - g.key_layer;
                break;
            case 2:
                key_type(" ");
                break;
            case 3:
                key_backspace();
                break;
            default:
                key_submit(c);
                return;
            }
        }
    }
    if ((g.key_mode == KeyMode::Message || g.key_mode == KeyMode::Edit) && !g.key_text.empty() && !g.demo &&
        g.now - g.last_typing > 8000 && (pad.cross || pad.triangle))
    {
        g.last_typing = g.now;
        c.typing(g.channel);
    }
}

void draw_keyboard(Surface &s, const State &st)
{
    s.fill(0, 0, kW, kContentH, 0x000000, 150);
    const int top = 470;
    s.shadow(0, top, kW, kContentH - top, 0, 40, 140);
    s.vgradient(0, top, kW, kContentH - top, kBg2, kBg1);
    s.fill(0, top, kW, 1, kLine);

    std::string title;
    switch (g.key_mode)
    {
    case KeyMode::Message:
        title = g.reply_to.empty() ? "Message " + std::string(g.channel_dm ? "@" : "#") + channel_title(st)
                                   : "Reply to " + g.reply_name;
        break;
    case KeyMode::Edit:
        title = "Edit message";
        break;
    case KeyMode::Token:
        title = "Discord token";
        break;
    case KeyMode::VoiceIds:
        title = "Join a voice channel by id";
        break;
    case KeyMode::Email:
        title = "E-mail or phone number of your Discord account";
        break;
    case KeyMode::Password:
        title = "Password for " + g.login_email;
        break;
    case KeyMode::Mfa:
        title = "Two-factor code";
        break;
    }
    const int x0 = 206;
    const int width = 1508;
    if (!g.reply_to.empty() && g.key_mode == KeyMode::Message)
        icon_reply(s, x0, top + 24, 26, kAccentSoft);
    s.text(x0 + (!g.reply_to.empty() && g.key_mode == KeyMode::Message ? 38 : 0), top + 22, title, Font::Title, kText);
    s.text_right(x0 + width, top + 28,
                 g.key_layer == 1 ? "Symbols" : g.key_shift ? "ABC" : "abc", Font::Small, kMuted);

    const int field_y = top + 70;
    if (g.key_mode == KeyMode::VoiceIds)
    {
        const char *labels[3] = {"Server ID", "Channel ID", "Name (optional)"};
        const int w = (width - 40) / 3;
        for (int i = 0; i < 3; ++i)
        {
            const int x = x0 + i * (w + 20);
            s.rrect(x, field_y, w, 76, 14, kBg3);
            if (i == g.key_field)
                s.rrect_outline(x, field_y, w, 76, 14, 2, kAccent);
            s.text(x + 18, field_y + 8, labels[i], Font::Small, i == g.key_field ? kAccentSoft : kMuted);
            std::string value = g.ids[i] + (i == g.key_field && (g.now / 500) % 2 ? "|" : "");
            s.text(x + 18, field_y + 36, ellipsize(value, Font::Body, w - 36), Font::Body, kText);
        }
    }
    else
    {
        s.rrect(x0, field_y, width, 76, 16, kBg3);
        s.rrect_outline(x0, field_y, width, 76, 16, 2, kAccent);
        std::string value = g.key_text;
        if (g.key_mode == KeyMode::Token)
        {
            value.assign(std::min<std::size_t>(g.key_text.size(), 60), '*');
            value += "   " + std::to_string(g.key_text.size()) + " characters";
        }
        if (g.key_mode == KeyMode::Password)
        {
            std::size_t letters = 0;
            for (const char byte : g.key_text)
                letters += (static_cast<unsigned char>(byte) & 0xc0) != 0x80;
            value.assign(std::min<std::size_t>(letters, 60), '*');
        }
        const int max_w = width - 48;
        // Show the end of long text.
        while (measure(value, Font::Body) > max_w && value.size() > 1)
        {
            std::size_t cut = 1;
            while (cut < value.size() && (static_cast<unsigned char>(value[cut]) & 0xc0) == 0x80)
                ++cut;
            value.erase(0, cut);
        }
        if (value.empty())
        {
            const char *placeholder = g.key_mode == KeyMode::Token ? "Type or paste nothing here: it stays on your console"
                                      : g.key_mode == KeyMode::Email    ? "you@example.com"
                                      : g.key_mode == KeyMode::Password ? "Your password only goes to Discord and is never saved"
                                      : g.key_mode == KeyMode::Mfa      ? "6-digit code from your authenticator app, or a backup code"
                                                                        : "Type with the keys below";
            s.text(x0 + 24, field_y + 24, placeholder, Font::Body, kFaint);
        }
        else
        {
            s.text(x0 + 24, field_y + 24, value, Font::Body, kText);
        }
        if ((g.now / 500) % 2 == 0)
            s.fill(x0 + 26 + measure(value, Font::Body), field_y + 22, 2, 30, kAccentSoft);
    }

    const int keys_y = field_y + 96;
    for (int row = 0; row < 4; ++row)
    {
        for (int col = 0; col < 11; ++col)
        {
            const int x = x0 + col * 138;
            const int y = keys_y + row * 72;
            const bool selected = g.key_row == row && g.key_col == col;
            if (selected)
            {
                s.rrect(x, y, 128, 62, 14, kAccent);
            }
            else
            {
                s.rrect(x, y, 128, 62, 14, kBg3);
            }
            s.text_center(x + 64, y + 14, key_at(row, col), Font::Title, selected ? kWhite : kText);
        }
    }
    int x = x0;
    const int y = keys_y + 4 * 72;
    for (int i = 0; i < 5; ++i)
    {
        const int w = kActionKeyW[i] - (i == 4 ? 8 : 0);
        const bool selected = g.key_row == 4 && g.key_col == i;
        const bool lit = (i == 0 && g.key_shift && g.key_layer == 0) || (i == 1 && g.key_layer == 1);
        Col fill = selected ? kAccent : i == 4 ? 0x3A2F8F : lit ? kBg4 : kBg3;
        s.rrect(x, y, w, 62, 14, fill);
        std::string label = kActions[i];
        if (i == 4)
            label = submit_label();
        if (i == 1)
            label = g.key_layer == 1 ? "abc" : "&123";
        s.text_center(x + w / 2, y + 18, label, Font::BodyBold, selected ? kWhite : kText);
        x += kActionKeyW[i] + 12;
    }
}

// ---------------------------------------------------------------- messages layout
struct Item
{
    int index = -1; // -1: the channel's welcome block
    bool header = false;
    std::vector<std::string> lines;
    int top = 0;
    int height = 0;
};

constexpr int kAvatar = 44;

std::vector<Item> layout_messages(const State &st, int width, int &total)
{
    std::vector<Item> items;
    const int text_w = width - 24 - kAvatar - 16 - 36;
    const int lh = line_height(Font::Body) + 5;
    int y = 0;
    if (!st.messages_more && !st.messages_loading)
    {
        Item welcome;
        welcome.height = 210;
        welcome.top = y;
        y += welcome.height;
        items.push_back(welcome);
    }
    for (std::size_t i = 0; i < st.messages.size(); ++i)
    {
        const ChatMessage &m = st.messages[i];
        Item item;
        item.index = static_cast<int>(i);
        bool header = i == 0 || !m.reply_author.empty() || m.system;
        if (!header)
        {
            const ChatMessage &previous = st.messages[i - 1];
            header = previous.author_id != m.author_id || previous.system ||
                     parse_iso(m.timestamp) - parse_iso(previous.timestamp) > 7 * 60;
        }
        item.header = header;
        std::string content = m.content;
        if (content.empty() && m.attachments.empty())
            content = m.system ? content : "";
        item.lines = content.empty() ? std::vector<std::string>{} : wrap(content, Font::Body, text_w, 12);
        int h = header ? 20 + 28 : 2;
        if (!m.reply_author.empty())
            h += 28;
        h += static_cast<int>(item.lines.size()) * lh;
        h += static_cast<int>(m.attachments.size()) * 50;
        if (!m.reactions.empty())
            h += 46;
        h += 6;
        item.top = y;
        item.height = h;
        y += h;
        items.push_back(std::move(item));
    }
    total = y + 16;
    return items;
}

void draw_welcome(Surface &s, Client &c, const State &st, int x, int y)
{
    if (g.channel_dm)
    {
        const DirectMessage *dm = find_dm(st, g.channel);
        if (dm)
            avatar(s, c, x, y + 20, 88, "user", dm->user_id, dm->avatar, dm->name);
        s.text(x, y + 120, dm ? dm->name : "Direct message", Font::Heading, kText);
        s.text(x, y + 168, "This is the beginning of your direct message history.", Font::Body, kMuted);
        return;
    }
    s.circle(x + 40, y + 60, 40, kBg4);
    icon_hash(s, x + 18, y + 38, 44, kText);
    s.text(x, y + 118, "Welcome to #" + channel_title(st) + "!", Font::Heading, kText);
    s.text(x, y + 166, "This is the start of the #" + channel_title(st) + " channel.", Font::Body, kMuted);
}

void draw_message(Surface &s, Client &c, const State &st, const Item &item, int x, int y, int width, bool selected)
{
    const ChatMessage &m = st.messages[static_cast<std::size_t>(item.index)];
    const int lh = line_height(Font::Body) + 5;
    if (m.mentions_me)
    {
        s.fill(x - 24, y, width + 24, item.height, kAmber, 22);
        s.fill(x - 24, y, 3, item.height, kAmber);
    }
    if (selected)
    {
        s.rrect(x - 12, y, width - 4, item.height, 12, kBg3);
        s.rrect(x - 12, y + 6, 4, item.height - 12, 2, kAccent);
    }
    int cy = y + (item.header ? 20 : 2);
    const int text_x = x + kAvatar + 16;
    if (!m.reply_author.empty())
    {
        s.line(x + kAvatar / 2.0f, cy + 16.0f, x + kAvatar / 2.0f, cy + 8.0f, 2.0f, kFaint);
        s.line(x + kAvatar / 2.0f, cy + 8.0f, static_cast<float>(text_x - 6), cy + 8.0f, 2.0f, kFaint);
        const std::string who = "@" + m.reply_author;
        const int w = s.text(text_x, cy - 2, who, Font::Small, kAccentSoft);
        s.text(text_x + w + 8, cy - 2, ellipsize(m.reply_text.empty() ? "Click to see attachment" : m.reply_text,
                                                 Font::Small, width - w - kAvatar - 80),
               Font::Small, kMuted);
        cy += 28;
    }
    if (item.header)
    {
        if (m.system)
        {
            icon_chevron(s, x + kAvatar / 2.0f, cy + 13.0f, 14.0f, false, kGreen);
        }
        else
        {
            avatar(s, c, x, cy, kAvatar, "user", m.author_id, m.avatar, m.author);
        }
        const Col name_color = m.system ? kMuted : kNameColors[hash_of(m.author_id + m.author) % 8];
        const int w = s.text(text_x, cy, m.author, Font::BodyBold, name_color);
        s.text(text_x + w + 12, cy + 3, time_label(m.timestamp, false), Font::Small, kFaint);
        cy += 28;
    }
    else if (selected)
    {
        s.text_right(text_x - 10, cy + 3, time_label(m.timestamp, true), Font::Small, kFaint);
    }
    for (std::size_t i = 0; i < item.lines.size(); ++i)
    {
        rich_line(s, text_x, cy, item.lines[i], m.system ? kMuted : kText);
        if (i + 1 == item.lines.size() && m.edited)
        {
            s.text(text_x + measure(item.lines[i], Font::Body) + 8, cy + 3, "(edited)", Font::Small, kFaint);
        }
        cy += lh;
    }
    for (const std::string &name : m.attachments)
    {
        const int w = std::min(width - kAvatar - 60, measure(name, Font::Body) + 72);
        s.rrect(text_x, cy + 4, w, 42, 10, kBg4);
        icon_clip(s, text_x + 12, cy + 12, 26, kAccentSoft);
        s.text(text_x + 48, cy + 13, ellipsize(name, Font::Body, w - 60), Font::Body, kAccentSoft);
        cy += 50;
    }
    if (!m.reactions.empty())
    {
        int rx = text_x;
        for (const Reaction &reaction : m.reactions)
        {
            const std::string label = reaction.emoji + "  " + std::to_string(reaction.count);
            const int w = measure(label, Font::Body) + 24;
            if (rx + w > x + width - 20)
                break;
            s.rrect(rx, cy + 6, w, 36, 10, reaction.me ? 0x2C2760 : kBg3);
            if (reaction.me)
                s.rrect_outline(rx, cy + 6, w, 36, 10, 2, kAccent);
            s.text(rx + 12, cy + 12, label, Font::Body, reaction.me ? kAccentSoft : kMuted);
            rx += w + 8;
        }
    }
}

// ---------------------------------------------------------------- screens
void draw_rail(Surface &s, Client &c, const State &st)
{
    s.fill(0, 0, kRailW, kContentH, kBg0);
    const int count = rail_count(st);
    const auto item_focus = [&](int index) { return g.zone == Zone::Rail && g.overlay == Overlay::None && g.rail_index == index; };

    // Home
    const bool home_active = g.guild.empty();
    logo(s, 22, 22, 60);
    if (home_active)
        s.rrect(0, 32, 6, 40, 3, kWhite);
    if (item_focus(0))
        focus_ring(s, 22, 22, 60, 60, 18);
    int dm_mentions = 0;
    for (const DirectMessage &dm : st.dms)
        dm_mentions += dm.mentions;
    if (dm_mentions > 0)
        badge(s, 88, 76, dm_mentions, kBg0);
    s.rrect(30, 100, 44, 3, 1, kLine);

    const int top = 120;
    const int step = 74;
    const int bottom = kContentH - 104;
    const int visible = std::max(1, (bottom - top) / step);
    const int guilds = static_cast<int>(st.guilds.size());
    const int focused_guild = g.rail_index - 1;
    if (focused_guild >= 0 && focused_guild < guilds)
    {
        if (focused_guild < g.rail_first)
            g.rail_first = focused_guild;
        if (focused_guild >= g.rail_first + visible)
            g.rail_first = focused_guild - visible + 1;
    }
    g.rail_first = std::clamp(g.rail_first, 0, std::max(0, guilds - visible));
    s.push_clip({0, top - 8, kRailW, bottom - top + 8});
    for (int i = g.rail_first; i < guilds && i < g.rail_first + visible; ++i)
    {
        const Guild &guild = st.guilds[static_cast<std::size_t>(i)];
        const int y = top + (i - g.rail_first) * step;
        const bool active = guild.id == g.guild;
        const int radius = active || item_focus(i + 1) ? 18 : 30;
        ImageRef icon = g.demo ? ImageRef{} : c.image("guild", guild.id, guild.icon);
        if (icon)
        {
            s.image(*icon, 22, y, 60, 60, Mask::Rounded, radius);
        }
        else
        {
            s.rrect(22, y, 60, 60, radius, active ? kAccent : kBg3);
            const std::string letters = first_letters(guild.name, 3);
            const Font font = measure(letters, Font::BodyBold) > 48 ? Font::Small : Font::BodyBold;
            s.text_center(52, y + (60 - line_height(font)) / 2, letters, font, kText);
        }
        if (active)
            s.rrect(0, y + 10, 6, 40, 3, kWhite);
        else if (guild.unread)
            s.rrect(0, y + 24, 6, 12, 3, kWhite);
        if (item_focus(i + 1))
            focus_ring(s, 22, y, 60, 60, radius);
        if (guild.mentions > 0)
            badge(s, 88, y + 54, guild.mentions, kBg0);
    }
    s.pop_clip();
    if (g.rail_first > 0)
        s.vgradient(0, top - 8, kRailW, 24, kBg0, kBg0, 200);
    if (g.rail_first + visible < guilds)
    {
        s.text_center(52, bottom - 22, "+" + std::to_string(guilds - g.rail_first - visible), Font::Small, kFaint);
    }

    // Settings
    const int sy = kContentH - 84;
    s.rrect(30, sy - 14, 44, 3, 1, kLine);
    s.circle(52, sy + 30, 30, item_focus(count - 1) ? kBg4 : kBg2);
    icon_gear(s, 36, sy + 14, 32, kMuted, item_focus(count - 1) ? kBg4 : kBg2);
    if (item_focus(count - 1))
        focus_ring(s, 22, sy, 60, 60, 30);
}

void draw_user_panel(Surface &s, Client &c, const State &st, int y)
{
    s.fill(kSideX, y, kSideW, kContentH - y, 0x0D0F16);
    const std::string name = st.me.name.empty() ? (g.demo ? "You" : "Not signed in") : st.me.name;
    avatar(s, c, kSideX + 16, y + 14, 44, "user", st.me.id, st.me.avatar, name);
    status_dot(s, kSideX + 16 + 38, y + 14 + 38, 7, st.me.status, 0x0D0F16);
    s.text(kSideX + 72, y + 14, ellipsize(name, Font::BodyBold, 170), Font::BodyBold, kText);
    s.text(kSideX + 72, y + 40, ellipsize(status_label(st.me.status), Font::Small, 170), Font::Small, kMuted);
    icon_mic(s, kSideX + 250, y + 22, 28, st.muted ? kRed : kMuted, st.muted);
    icon_headphones(s, kSideX + 286, y + 22, 28, st.deafened ? kRed : kMuted, st.deafened);
}

void draw_voice_panel(Surface &s, const State &st, int y)
{
    s.fill(kSideX, y, kSideW, 92, 0x0D0F16);
    s.fill(kSideX + 16, y, kSideW - 32, 1, kLine);
    const bool connected = st.call_state == "connected";
    icon_signal(s, kSideX + 18, y + 16, 22, connected ? kGreen : kAmber);
    s.text(kSideX + 50, y + 14, connected ? "Voice Connected" : "Connecting\xE2\x80\xA6", Font::BodyBold,
           connected ? kGreen : kAmber);
    std::string where = st.call_channel_name.empty() ? "Voice channel" : st.call_channel_name;
    const Guild *guild = find_guild(st, std::to_string(st.call_guild));
    if (st.call_guild == 0)
        where = "Call with " + where;
    else if (guild)
        where += " / " + guild->name;
    s.text(kSideX + 18, y + 46, ellipsize(where, Font::Small, 220), Font::Small, kMuted);
    if (connected && st.call_since > 0 && g.unix_now > static_cast<long long>(st.call_since))
    {
        const long long elapsed = g.unix_now - static_cast<long long>(st.call_since);
        char buffer[32];
        std::snprintf(buffer, sizeof buffer, "%lld:%02lld:%02lld", elapsed / 3600, elapsed / 60 % 60, elapsed % 60);
        s.text(kSideX + 18, y + 66, buffer, Font::Small, kFaint);
    }
    button_glyph(s, kSideX + 272, y + 28, Button::Triangle);
}

void draw_sidebar(Surface &s, Client &c, const State &st)
{
    s.fill(kSideX, 0, kSideW, kContentH, kBg1);
    const bool home = g.guild.empty();
    const Guild *guild = home ? nullptr : find_guild(st, g.guild);
    s.text(kSideX + 20, 20, ellipsize(home ? "Home" : guild ? guild->name : "Server", Font::Title, kSideW - 40),
           Font::Title, kText);
    s.fill(kSideX, kHeaderH - 1, kSideW, 1, kLine);

    int panel_top = kContentH - 76;
    if (in_call(st))
        panel_top -= 92;
    const std::vector<Row> rows = sidebar_rows(st);
    clamp_side_index(rows);

    const int list_top = kHeaderH + 8;
    const int list_h = panel_top - list_top - 8;
    int content = 0;
    int focus_top = 0;
    int focus_h = 0;
    for (std::size_t i = 0; i < rows.size(); ++i)
    {
        if (static_cast<int>(i) == g.side_index)
        {
            focus_top = content;
            focus_h = rows[i].height;
        }
        content += rows[i].height;
    }
    if (focus_top < g.side_scroll)
        g.side_scroll = focus_top;
    if (focus_top + focus_h > g.side_scroll + list_h)
        g.side_scroll = focus_top + focus_h - list_h;
    g.side_scroll = std::clamp(g.side_scroll, 0, std::max(0, content - list_h));

    s.push_clip({kSideX, list_top, kSideW, list_h});
    int y = list_top - g.side_scroll;
    const bool focused_zone = g.zone == Zone::Sidebar && g.overlay == Overlay::None;
    for (std::size_t i = 0; i < rows.size(); ++i)
    {
        const Row &row = rows[i];
        const bool focus = focused_zone && static_cast<int>(i) == g.side_index;
        const int x = kSideX + 10;
        const int w = kSideW - 20;
        if (y + row.height < list_top || y > list_top + list_h)
        {
            y += row.height;
            continue;
        }
        switch (row.kind)
        {
        case RowKind::Friends:
        {
            const bool active = home && g.home == HomeMode::Friends && g.channel.empty();
            if (active)
                s.rrect(x, y + 4, w, row.height - 8, 10, kBg4);
            icon_people(s, x + 14, y + 13, 26, active ? kText : kMuted);
            s.text(x + 54, y + 13, "Friends", Font::BodyBold, active ? kText : kMuted);
            int pending = 0;
            for (const Friend &f : st.friends)
                pending += f.kind == FriendKind::Incoming ? 1 : 0;
            if (pending > 0)
                badge(s, x + w - 12, y + row.height / 2, pending, kBg1);
            break;
        }
        case RowKind::Label:
            s.text(x + 12, y + 16, "DIRECT MESSAGES", Font::Small, kFaint);
            break;
        case RowKind::Dm:
        {
            const DirectMessage &dm = st.dms[static_cast<std::size_t>(row.index)];
            const bool active = g.channel_dm && dm.id == g.channel;
            if (active)
                s.rrect(x, y + 3, w, row.height - 6, 10, kBg4);
            avatar(s, c, x + 10, y + 9, 38, "user", dm.user_id, dm.avatar, dm.name);
            if (!dm.group)
                status_dot(s, x + 10 + 33, y + 9 + 33, 6, dm.status, active ? kBg4 : kBg1);
            const bool bright = active || dm.unread || dm.mentions > 0;
            s.text(x + 60, y + (dm.group ? 8 : 16), ellipsize(dm.name, bright ? Font::BodyBold : Font::Body, w - 110),
                   bright ? Font::BodyBold : Font::Body, bright ? kText : kMuted);
            if (dm.group)
                s.text(x + 60, y + 32, "Group", Font::Small, kFaint);
            if (dm.mentions > 0)
                badge(s, x + w - 10, y + row.height / 2, dm.mentions, kBg1);
            else if (dm.unread)
                s.circle(x + w - 18, y + row.height / 2.0f, 4, kText);
            break;
        }
        case RowKind::Category:
        {
            const Channel &channel = st.channels[static_cast<std::size_t>(row.index)];
            const bool collapsed = g.collapsed.count(channel.id) != 0;
            icon_chevron(s, x + 12.0f, y + 26.0f, 9.0f, !collapsed, kFaint);
            std::string name = channel.name;
            for (char &ch : name)
                ch = static_cast<char>(std::toupper(static_cast<unsigned char>(ch)));
            s.text(x + 26, y + 16, ellipsize(name, Font::Small, w - 40), Font::Small, kFaint);
            break;
        }
        case RowKind::Channel:
        {
            const Channel &channel = st.channels[static_cast<std::size_t>(row.index)];
            const unsigned long long numeric = std::strtoull(channel.id.c_str(), nullptr, 10);
            const bool active = (!g.channel_dm && channel.id == g.channel) ||
                                (channel.voice() && in_call(st) && st.call_channel == numeric);
            if (active)
                s.rrect(x, y + 2, w, row.height - 4, 8, kBg4);
            const bool bright = active || channel.unread || channel.mentions > 0;
            if (channel.unread && !active)
                s.rrect(kSideX, y + 14, 4, 12, 2, kText);
            const Col icon_color = bright ? kText : kFaint;
            if (channel.voice())
                icon_speaker(s, x + 12, y + 10, 20, icon_color);
            else
                icon_hash(s, x + 12, y + 10, 20, icon_color);
            if (channel.kind == ChannelKind::News)
                s.circle(x + 30.0f, y + 12.0f, 4.0f, icon_color);
            s.text(x + 42, y + 8, ellipsize(channel.name, bright ? Font::BodyBold : Font::Body, w - 90),
                   bright ? Font::BodyBold : Font::Body, bright ? kText : kMuted);
            if (channel.mentions > 0)
                badge(s, x + w - 8, y + row.height / 2, channel.mentions, kBg1);
            break;
        }
        case RowKind::VoiceMember:
        {
            const VoiceMember &member = st.voice_members[static_cast<std::size_t>(row.index)];
            avatar(s, c, x + 40, y + 5, 22, "user", member.user_id, member.avatar, member.name);
            s.text(x + 72, y + 5, ellipsize(member.name, Font::Small, w - 130), Font::Small, kMuted);
            int ix = x + w - 22;
            if (member.deafened)
            {
                icon_headphones(s, ix, y + 6, 18, kRed, true);
                ix -= 22;
            }
            else if (member.muted)
            {
                icon_mic(s, ix, y + 6, 18, kRed, true);
                ix -= 22;
            }
            if (member.streaming)
            {
                s.rrect(ix - 34, y + 7, 46, 18, 5, kRed);
                s.text(ix - 30, y + 7, "LIVE", Font::Small, kWhite);
            }
            break;
        }
        }
        if (focus)
            focus_ring(s, x + 2, y + 3, w - 4, row.height - 6, 10);
        y += row.height;
    }
    if (rows.size() <= 2 && !home)
    {
        s.text(kSideX + 30, list_top + 20, st.channels_loading ? "Loading channels\xE2\x80\xA6" : "No channels", Font::Body,
               kFaint);
    }
    if (home && st.dms.empty())
    {
        s.text(kSideX + 30, list_top + 120, st.dms_loaded ? "No conversations yet" : "Loading\xE2\x80\xA6", Font::Body,
               kFaint);
    }
    s.pop_clip();

    if (in_call(st))
        draw_voice_panel(s, st, panel_top);
    draw_user_panel(s, c, st, kContentH - 76);
}

void draw_header(Surface &s, const State &st)
{
    const int x = kMainX;
    const int w = main_width();
    s.fill(x, 0, w, kHeaderH, kBg2);
    s.fill(x, kHeaderH - 1, w, 1, kLine);
    if (g.guild.empty() && !g.channel_dm)
    {
        icon_people(s, x + 26, 20, 28, kMuted);
        s.text(x + 66, 20, "Friends", Font::Title, kText);
        const char *tabs[3] = {"Online", "All", "Pending"};
        int tx = x + 200;
        s.fill(tx - 20, 22, 1, 26, kLine);
        for (int i = 0; i < 3; ++i)
        {
            const int tw = measure(tabs[i], Font::BodyBold) + 28;
            if (g.friend_tab == i)
                s.rrect(tx, 16, tw, 36, 8, kBg4);
            s.text(tx + 14, 22, tabs[i], Font::BodyBold, g.friend_tab == i ? kText : kMuted);
            tx += tw + 8;
        }
        return;
    }
    const std::string title = channel_title(st);
    int tx = x + 26;
    if (g.channel_dm)
    {
        const DirectMessage *dm = find_dm(st, g.channel);
        s.text(tx, 20, "@", Font::Title, kFaint);
        tx += 30;
        const int nw = s.text(tx, 20, ellipsize(title, Font::Title, w / 2), Font::Title, kText);
        if (dm && !dm->group)
        {
            status_dot(s, tx + nw + 16.0f, 35.0f, 6.0f, dm->status, kBg2);
        }
    }
    else
    {
        const Channel *channel = find_channel(st, g.channel);
        if (channel && channel->voice())
            icon_speaker(s, tx, 22, 26, kFaint);
        else
            icon_hash(s, tx, 22, 26, kFaint);
        tx += 40;
        const int nw = s.text(tx, 20, ellipsize(title, Font::Title, w / 3), Font::Title, kText);
        if (channel && !channel->topic.empty())
        {
            s.fill(tx + nw + 20, 22, 1, 26, kLine);
            s.text(tx + nw + 40, 26, ellipsize(channel->topic, Font::Small, w - nw - 300), Font::Small, kMuted);
        }
    }
    const bool live = st.gateway == "ready";
    const std::string label = g.demo ? "Preview" : live ? "Live" : st.gateway == "connecting" ? "Connecting" : "Polling";
    const int lw = measure(label, Font::Small) + 40;
    s.rrect(x + w - lw - 24, 20, lw, 30, 15, kBg3);
    s.circle(x + w - lw - 24 + 16.0f, 35.0f, 5.0f, live || g.demo ? kGreen : kAmber);
    s.text(x + w - lw - 24 + 28, 25, label, Font::Small, kMuted);
}

void draw_loading_dots(Surface &s, int cx, int y)
{
    for (int i = 0; i < 3; ++i)
    {
        const int phase = static_cast<int>((g.now / 160 + static_cast<unsigned long long>(3 - i)) % 3);
        s.circle(static_cast<float>(cx - 18 + i * 18), static_cast<float>(y), 5.0f, kMuted, phase == 0 ? 255 : 110);
    }
}

void draw_messages(Surface &s, Client &c, const State &st)
{
    const int x = kMainX;
    const int w = main_width();
    const int top = kHeaderH;
    const int bottom = kContentH - kComposerH;
    const int view_h = bottom - top;
    s.fill(x, top, w, bottom - top, kBg2);

    if (st.messages_loading && st.messages.empty())
    {
        draw_loading_dots(s, x + w / 2, top + view_h / 2);
        return;
    }
    int total = 0;
    const std::vector<Item> items = layout_messages(st, w, total);
    // Keep the selected message on screen.
    if (!g.sel_msg.empty())
    {
        for (const Item &item : items)
        {
            if (item.index >= 0 && st.messages[static_cast<std::size_t>(item.index)].id == g.sel_msg)
            {
                const float top_from_bottom = static_cast<float>(total - item.top);
                const float bottom_from_bottom = static_cast<float>(total - item.top - item.height);
                if (top_from_bottom - g.scroll_target > view_h - 30)
                    g.scroll_target = top_from_bottom - static_cast<float>(view_h) + 30;
                if (bottom_from_bottom - g.scroll_target < 20)
                    g.scroll_target = std::max(0.0f, bottom_from_bottom - 20);
                break;
            }
        }
    }
    else
    {
        g.scroll_target = 0.0f;
    }
    g.scroll_target = std::clamp(g.scroll_target, 0.0f, static_cast<float>(std::max(0, total - view_h)));
    g.scroll += (g.scroll_target - g.scroll) * 0.35f;
    if (std::fabs(g.scroll - g.scroll_target) < 0.5f)
        g.scroll = g.scroll_target;

    s.push_clip({x, top, w, view_h});
    const int base = bottom - total + static_cast<int>(g.scroll);
    const bool focused = g.zone == Zone::Main && g.overlay != Overlay::Keyboard;
    for (const Item &item : items)
    {
        const int y = base + item.top;
        if (y + item.height < top || y > bottom)
            continue;
        if (item.index < 0)
        {
            draw_welcome(s, c, st, x + 28, y + 8);
            continue;
        }
        const ChatMessage &m = st.messages[static_cast<std::size_t>(item.index)];
        draw_message(s, c, st, item, x + 24, y, w - 24, (focused || g.overlay == Overlay::Actions) && m.id == g.sel_msg);
    }
    if (st.older_loading)
        draw_loading_dots(s, x + w / 2, top + 24);
    s.pop_clip();
    // Fade under the header.
    s.vgradient(x, top, w, 16, kBg2, kBg2, 0);
    if (g.scroll > 400.0f)
    {
        const int pw = 260;
        const int px = x + (w - pw) / 2;
        s.rrect(px, bottom - 54, pw, 40, 20, kAccent);
        s.text_center(px + pw / 2, bottom - 46, "Jump to present  \xE2\x86\x93", Font::Small, kWhite);
    }
}

void draw_composer(Surface &s, const State &st)
{
    const int x = kMainX + 24;
    const int w = main_width() - 48;
    const int y = kContentH - kComposerH + 12;
    s.fill(kMainX, kContentH - kComposerH, main_width(), kComposerH, kBg2);
    const bool focus = g.zone == Zone::Main && g.sel_msg.empty() && g.overlay == Overlay::None;
    s.rrect(x, y, w, 62, 16, kBg3);
    if (focus)
        s.rrect_outline(x, y, w, 62, 16, 2, kAccent);
    s.circle(x + 34.0f, y + 31.0f, 15.0f, kBg4);
    icon_plus(s, x + 34.0f, y + 31.0f, 14.0f, 3.0f, kMuted);
    const auto draft = g.drafts.find(g.channel);
    const bool has_draft = draft != g.drafts.end() && !draft->second.empty();
    std::string text = has_draft ? draft->second
                                 : "Message " + std::string(g.channel_dm ? "@" : "#") + channel_title(st);
    s.text(x + 66, y + 18, ellipsize(text, Font::Body, w - 260), Font::Body, has_draft ? kText : kFaint);
    button_glyph(s, x + w - 130, y + 16, Button::Options);
    s.text(x + w - 82, y + 20, "Write", Font::Small, kMuted);

    const auto typing = st.typing.find(g.channel);
    if (typing != st.typing.end() && !typing->second.empty())
    {
        std::string who = typing->second[0].name;
        if (typing->second.size() == 2)
            who += " and " + typing->second[1].name;
        else if (typing->second.size() > 2)
            who = "Several people";
        who += typing->second.size() == 1 ? " is typing\xE2\x80\xA6" : " are typing\xE2\x80\xA6";
        for (int i = 0; i < 3; ++i)
        {
            const int phase = static_cast<int>((g.now / 180 + static_cast<unsigned long long>(3 - i)) % 3);
            s.circle(static_cast<float>(x + 10 + i * 10), static_cast<float>(y + 82), 3.5f, kText, phase == 0 ? 255 : 100);
        }
        s.text(x + 46, y + 70, ellipsize(who, Font::Small, w - 60), Font::Small, kMuted);
    }
}

std::vector<const Friend *> friend_list(const State &st)
{
    std::vector<const Friend *> list;
    for (const Friend &f : st.friends)
    {
        const bool pending = f.kind == FriendKind::Incoming || f.kind == FriendKind::Outgoing;
        if (g.friend_tab == 0 && f.kind == FriendKind::Friend && is_online(f.status))
            list.push_back(&f);
        else if (g.friend_tab == 1 && f.kind == FriendKind::Friend)
            list.push_back(&f);
        else if (g.friend_tab == 2 && pending)
            list.push_back(&f);
    }
    return list;
}

void draw_friends(Surface &s, Client &c, const State &st)
{
    const int x = kMainX;
    const int w = main_width();
    s.fill(x, kHeaderH, w, kContentH - kHeaderH, kBg2);
    const std::vector<const Friend *> list = friend_list(st);
    const char *headings[3] = {"ONLINE", "ALL FRIENDS", "PENDING"};
    s.text(x + 32, kHeaderH + 26, std::string(headings[g.friend_tab]) + " \xE2\x80\x94 " + std::to_string(list.size()),
           Font::Small, kFaint);
    if (list.empty())
    {
        const int cy = kHeaderH + (kContentH - kHeaderH) / 2 - 60;
        s.circle(x + w / 2.0f, cy - 40.0f, 56.0f, kBg3);
        icon_people(s, x + w / 2 - 30, cy - 70, 60, kFaint);
        const char *empty = !st.friends_loaded ? "Loading friends\xE2\x80\xA6"
                            : g.friend_tab == 0 ? "No one's around right now."
                            : g.friend_tab == 2 ? "There are no pending friend requests."
                                                : "You have no friends added yet.";
        s.text_center(x + w / 2, cy + 40, empty, Font::Body, kMuted);
        return;
    }
    g.friend_index = std::clamp(g.friend_index, 0, static_cast<int>(list.size()) - 1);
    const int row_h = 72;
    const int top = kHeaderH + 60;
    const int visible = (kContentH - top - 20) / row_h;
    const int first = std::max(0, g.friend_index - visible + 1);
    for (int i = first; i < static_cast<int>(list.size()) && i < first + visible; ++i)
    {
        const Friend &f = *list[static_cast<std::size_t>(i)];
        const int y = top + (i - first) * row_h;
        const bool focus = g.zone == Zone::Main && g.friend_index == i && g.overlay == Overlay::None;
        if (focus)
            s.rrect(x + 20, y, w - 40, row_h - 6, 12, kBg3);
        s.fill(x + 32, y - 1, w - 64, 1, kLine);
        avatar(s, c, x + 36, y + 12, 44, "user", f.user_id, f.avatar, f.name);
        status_dot(s, x + 36 + 38.0f, y + 12 + 38.0f, 7.0f, f.status, focus ? kBg3 : kBg2);
        const int nw = s.text(x + 96, y + 10, f.name, Font::BodyBold, kText);
        s.text(x + 96 + nw + 10, y + 13, f.username, Font::Small, kFaint);
        const char *sub = f.kind == FriendKind::Incoming ? "Incoming friend request"
                          : f.kind == FriendKind::Outgoing ? "Outgoing friend request"
                                                           : nullptr;
        s.text(x + 96, y + 38, sub ? sub : status_label(f.status), Font::Small, kMuted);
        if (focus)
        {
            Hints hints;
            if (f.kind == FriendKind::Incoming)
                hints = {{Button::Cross, "Accept"}, {Button::Square, "Ignore"}};
            else if (f.kind == FriendKind::Friend)
                hints = {{Button::Cross, "Message"}};
            draw_hints(s, hints, x + w - 44, y + 18);
        }
    }
}

void draw_right(Surface &s, Client &c, const State &st)
{
    if (!g.show_right)
        return;
    const int x = kW - kRightW;
    s.fill(x, 0, kRightW, kContentH, kBg1);
    s.fill(x, 0, 1, kContentH, kLine);
    int y = 0;
    const DirectMessage *dm = g.channel_dm ? find_dm(st, g.channel) : nullptr;
    if (dm && !dm->group)
    {
        // Profile
        s.vgradient(x + 1, 0, kRightW - 1, 120, kAccent, 0x3A2F8F);
        s.circle(x + 70.0f, 128.0f, 56.0f, kBg1);
        avatar(s, c, x + 22, 80, 96, "user", dm->user_id, dm->avatar, dm->name);
        status_dot(s, x + 22 + 82.0f, 80 + 82.0f, 11.0f, dm->status, kBg1);
        s.text(x + 24, 196, ellipsize(dm->name, Font::Heading, kRightW - 48), Font::Heading, kText);
        s.text(x + 24, 244, status_label(dm->status), Font::Body, kMuted);
        s.rrect(x + 20, 290, kRightW - 40, 1, 0, kLine);
        y = 300;
    }
    else
    {
        s.text(x + 24, 22, "Active Now", Font::Title, kText);
        y = 72;
    }
    if (in_call(st))
    {
        card(s, x + 16, y + 8, kRightW - 32, 150, 16, kBg3);
        const bool real = st.voice_engine == "discord";
        const bool live = real && st.call_state == "connected";
        icon_signal(s, x + 34, y + 28, 20, live ? kGreen : kAmber);
        s.text(x + 64, y + 24, live ? "In a voice call" : real ? "Connecting\xE2\x80\xA6" : "Preview call",
               Font::BodyBold, live ? kGreen : kAmber);
        s.text(x + 34, y + 58, ellipsize(st.call_channel_name, Font::Body, kRightW - 80), Font::Body, kText);
        // Who Discord says is in the channel; who talks comes from the engine.
        int ax = x + 34;
        int shown = 0;
        const std::string channel = std::to_string(st.call_channel);
        for (const VoiceMember &m : st.voice_members)
        {
            if (shown == 6)
                break;
            if (st.call_guild == 0 || m.channel != channel || m.user_id == st.me.id)
                continue;
            for (const Participant &p : st.participants)
                if (real && p.speaking && std::to_string(p.id) == m.user_id)
                    s.circle(ax + 18.0f, y + 116.0f, 21.0f, kGreen);
            avatar(s, c, ax, y + 98, 36, "user", m.user_id, m.avatar, m.name);
            ax += 42;
            ++shown;
        }
        if (shown == 0)
            s.text(x + 34, y + 104, "Just you so far", Font::Small, kMuted);
        y += 176;
    }
    s.text(x + 24, y + 12, "FRIENDS ONLINE", Font::Small, kFaint);
    y += 44;
    int shown = 0;
    for (const Friend &f : st.friends)
    {
        if (f.kind != FriendKind::Friend || !is_online(f.status))
            continue;
        if (y + 60 > kContentH - 10)
            break;
        avatar(s, c, x + 24, y, 40, "user", f.user_id, f.avatar, f.name);
        status_dot(s, x + 24 + 34.0f, y + 34.0f, 6.0f, f.status, kBg1);
        s.text(x + 78, y, ellipsize(f.name, Font::BodyBold, kRightW - 100), Font::BodyBold, kText);
        s.text(x + 78, y + 24, status_label(f.status), Font::Small, kMuted);
        y += 58;
        ++shown;
    }
    if (shown == 0)
    {
        s.text(x + 24, y, st.friends_loaded ? "It's quiet for now." : "Loading\xE2\x80\xA6", Font::Body, kMuted);
    }
}

Hints current_hints(const State &st)
{
    Hints hints;
    switch (g.overlay)
    {
    case Overlay::Keyboard:
        hints = {{Button::Cross, "Type"}, {Button::Square, "Delete"}, {Button::Triangle, "Space"},
                 {Button::L2, "Shift"}, {Button::R2, "Symbols"}};
        if (g.key_mode == KeyMode::VoiceIds)
            hints.push_back({Button::R1, "Next field"});
        hints.push_back({Button::Options, submit_label()});
        hints.push_back({Button::Circle, "Close"});
        return hints;
    case Overlay::Actions:
        return {{Button::Dpad, "Choose"}, {Button::Cross, "Select"}, {Button::Circle, "Back"}};
    case Overlay::Voice:
    case Overlay::Settings:
    case Overlay::Pins:
        return {{Button::Cross, "Select"}, {Button::Circle, "Close"}};
    case Overlay::Call:
        return {{Button::Dpad, "Move"}, {Button::Cross, "Select"}, {Button::Square, st.muted ? "Unmute" : "Mute"},
                {Button::Triangle, "Leave call"}, {Button::Circle, "Back to chats"}};
    case Overlay::None:
        break;
    }
    if (!st.discord_linked && !g.demo)
    {
        if (g.show_auth_log)
            return {{Button::Triangle, "Close log"}};
        std::vector<std::pair<Button, std::string>> login;
        if (st.auth_status == "ENTER 2FA CODE" || st.auth_status == "WRONG 2FA CODE")
            login = {{Button::Cross, "Enter code"}, {Button::Circle, "Cancel"}};
        else if (g.login_flow || st.qr_width > 0)
            login = {{Button::Circle, "Cancel"}};
        else
            login = {{Button::Dpad, "Choose"}, {Button::Cross, "Continue"}};
        if (!st.auth_log.empty())
            login.insert(login.begin(), {Button::Triangle, "Login log"});
        return login;
    }
    switch (g.zone)
    {
    case Zone::Rail:
        hints = {{Button::Cross, "Open"}, {Button::L1, ""}, {Button::R1, "Switch server"}};
        break;
    case Zone::Sidebar:
        hints = {{Button::Cross, "Open"}, {Button::L2, ""}, {Button::R2, "Switch channel"}};
        break;
    case Zone::Main:
        if (!g.channel.empty())
            hints = {{Button::Cross, g.sel_msg.empty() ? "Write" : "Actions"}, {Button::RStick, "Scroll"}};
        break;
    }
    if (!g.channel.empty())
        hints.push_back({Button::Options, "Message"});
    hints.push_back({Button::Triangle, in_call(st)                          ? "Call"
                                       : g.channel_dm && !g.channel.empty() ? "Start call"
                                                                            : "Voice"});
    if (in_call(st))
        hints.push_back({Button::Square, st.muted ? "Unmute" : "Mute"});
    return hints;
}

void draw_footer(Surface &s, const State &st)
{
    s.fill(0, kContentH, kW, kFooterH, kBg0);
    s.fill(0, kContentH, kW, 1, kLine);
    const bool online = st.linked;
    s.circle(28.0f, kContentH + 26.0f, 6.0f, g.demo ? kAccent : online ? kGreen : kRed);
    std::string status = g.demo         ? "Local preview: nothing is sent to Discord"
                         : st.outdated  ? "Voice service refused this app: update yapvoice-daemon.elf"
                         : online       ? "Voice service connected" + (st.daemon_version.empty() ? "" : "  v" + st.daemon_version)
                                        : "Voice service offline: start yapvoice-daemon.elf with your payload loader";
    if (g.now < g.notice_until)
        status = g.notice;
    s.text(46, kContentH + 15, ellipsize(status, Font::Small, 760), Font::Small,
           g.now < g.notice_until ? g.notice_color : st.outdated ? kRed : kMuted);
    if (!st.last_error.empty() && g.now >= g.notice_until)
    {
        s.text(46 + measure(status, Font::Small) + 24, kContentH + 15,
               ellipsize(st.last_error, Font::Small, 600), Font::Small, kRed);
    }
    draw_hints(s, current_hints(st), kW - 28, kContentH + 11);
}

// ---------------------------------------------------------------- overlays
struct ActionItem
{
    int id;
    std::string label;
};

enum ActionId
{
    kActReact,
    kActReply,
    kActEdit,
    kActDelete,
    kActPins,
    kActMention
};

std::vector<ActionItem> action_items(const ChatMessage &m)
{
    std::vector<ActionItem> items = {{kActReact, "Add Reaction"}, {kActReply, "Reply"}, {kActMention, "Mention"}};
    if (m.mine)
    {
        items.push_back({kActEdit, "Edit Message"});
        items.push_back({kActDelete, g.confirm_delete ? "Press again to delete" : "Delete Message"});
    }
    items.push_back({kActPins, "Pinned Messages"});
    return items;
}

void draw_actions(Surface &s, Client &c, const State &st)
{
    const ChatMessage *m = find_message(st, g.action_msg);
    if (!m)
    {
        g.overlay = Overlay::None;
        return;
    }
    const std::vector<ActionItem> items = action_items(*m);
    const int w = 440;
    const int h = 80 + 66 + (static_cast<int>(items.size()) - 1) * 56 + 12;
    const int x = kMainX + main_width() - w - 40;
    const int y = std::max(90, (kContentH - h) / 2);
    card(s, x, y, w, h, 18, kBg3);
    avatar(s, c, x + 22, y + 20, 32, "user", m->author_id, m->avatar, m->author);
    s.text(x + 66, y + 18, ellipsize(m->author, Font::BodyBold, w - 90), Font::BodyBold, kText);
    s.text(x + 66, y + 42, ellipsize(m->content.empty() ? "Attachment" : m->content, Font::Small, w - 90), Font::Small,
           kMuted);
    int iy = y + 80;
    for (std::size_t i = 0; i < items.size(); ++i)
    {
        const bool focus = static_cast<int>(i) == g.action_index;
        const ActionItem &item = items[i];
        if (item.id == kActReact)
        {
            // Quick reactions row.
            int ex = x + 18;
            for (int e = 0; e < kQuickEmojiCount; ++e)
            {
                const bool selected = focus && g.emoji_index == e;
                s.rrect(ex, iy + 4, 46, 46, 12, selected ? kAccent : kBg4);
                s.text_center(ex + 23, iy + 13, kQuickEmoji[e], Font::Body, kText);
                ex += 51;
            }
            iy += 66;
            continue;
        }
        if (focus)
            s.rrect(x + 12, iy, w - 24, 50, 10, item.id == kActDelete ? kRed : kAccent);
        const Col color = focus ? kWhite : item.id == kActDelete ? kRed : kText;
        switch (item.id)
        {
        case kActReply:
            icon_reply(s, x + 28, iy + 12, 26, color);
            break;
        case kActEdit:
            icon_pencil(s, x + 28, iy + 12, 26, color);
            break;
        case kActDelete:
            icon_trash(s, x + 28, iy + 12, 26, color);
            break;
        case kActPins:
            icon_pin(s, x + 28, iy + 12, 26, color);
            break;
        default:
            s.text(x + 32, iy + 12, "@", Font::BodyBold, color);
            break;
        }
        s.text(x + 70, iy + 13, item.label, Font::BodyBold, color);
        iy += 56;
    }
}

void run_action(Client &c, const State &st)
{
    const ChatMessage *m = find_message(st, g.action_msg);
    if (!m)
        return;
    const std::vector<ActionItem> items = action_items(*m);
    const ActionItem &item = items[static_cast<std::size_t>(std::clamp(g.action_index, 0, static_cast<int>(items.size()) - 1))];
    switch (item.id)
    {
    case kActReact:
    {
        const std::string emoji = kQuickEmoji[g.emoji_index];
        bool mine = false;
        for (const Reaction &r : m->reactions)
            if (r.emoji == emoji && r.me)
                mine = true;
        if (g.demo)
        {
            ChatMessage &edit = const_cast<ChatMessage &>(*m);
            auto found = std::find_if(edit.reactions.begin(), edit.reactions.end(), [&](const Reaction &r) { return r.emoji == emoji; });
            if (found == edit.reactions.end())
                edit.reactions.push_back({emoji, 1, true});
            else if (!found->me)
            {
                ++found->count;
                found->me = true;
            }
        }
        else
        {
            c.react(g.channel, m->id, emoji, !mine);
        }
        g.overlay = Overlay::None;
        break;
    }
    case kActReply:
        g.reply_to = m->id;
        g.reply_name = m->author;
        open_keyboard(KeyMode::Message);
        break;
    case kActMention:
        g.drafts[g.channel] += "@" + m->author + " ";
        open_keyboard(KeyMode::Message);
        break;
    case kActEdit:
        g.edit_id = m->id;
        g.key_text = m->content;
        open_keyboard(KeyMode::Edit);
        g.key_text = m->content;
        g.key_shift = false;
        break;
    case kActDelete:
        if (!g.confirm_delete)
        {
            g.confirm_delete = true;
            return;
        }
        if (!g.demo)
            c.delete_message(g.channel, m->id);
        else
        {
            auto &messages = c.mutable_state().messages;
            const std::string id = m->id;
            messages.erase(std::remove_if(messages.begin(), messages.end(), [&](const ChatMessage &x) { return x.id == id; }),
                           messages.end());
        }
        g.sel_msg.clear();
        g.overlay = Overlay::None;
        break;
    case kActPins:
        if (!g.demo)
            c.request_pins(g.channel);
        g.pin_index = 0;
        g.overlay = Overlay::Pins;
        break;
    default:
        break;
    }
}

struct VoiceButton
{
    int id;
    std::string label;
    Col color;
};

std::vector<VoiceButton> voice_buttons(const State &st)
{
    std::vector<VoiceButton> buttons;
    if (in_call(st))
    {
        buttons.push_back({0, st.muted ? "Unmute" : "Mute", st.muted ? kRed : kText});
        buttons.push_back({1, st.deafened ? "Undeafen" : "Deafen", st.deafened ? kRed : kText});
        buttons.push_back({2, "Disconnect", kRed});
    }
    else
    {
        buttons.push_back({3, "Join last channel", kGreen});
    }
    buttons.push_back({4, "Join by id", kText});
    return buttons;
}

void draw_voice(Surface &s, Client &c, const State &st)
{
    s.fill(0, 0, kW, kContentH, 0x000000, 140);
    const int w = 600;
    const int x = kW - w;
    s.shadow(x, 0, w, kContentH, 0, 40, 160);
    s.vgradient(x, 0, w, kContentH, 0x1B1838, kBg1);
    s.text(x + 40, 36, "Voice", Font::Heading, kText);
    const bool connected = st.call_state == "connected";
    const bool connecting = st.call_state == "connecting";
    const Col tone = connected ? kGreen : connecting ? kAmber : kFaint;
    s.rrect(x + 40, 100, w - 80, 220, 22, kBg3);
    card_gradient(s, x + 40, 100, w - 80, 220, 22, 70, mix(kBg3, tone, 70), kBg3);
    icon_signal(s, x + 70, 132, 26, tone);
    s.text(x + 110, 130, connected ? "Connected" : connecting ? "Connecting\xE2\x80\xA6" : "Not in a call",
           Font::BodyBold, tone);
    s.text(x + 70, 178,
           ellipsize(st.call_channel_name.empty() ? "Pick a voice channel" : st.call_channel_name, Font::Heading, w - 160),
           Font::Heading, kText);
    if (connected && st.call_since > 0 && g.unix_now > static_cast<long long>(st.call_since))
    {
        const long long elapsed = g.unix_now - static_cast<long long>(st.call_since);
        char buffer[32];
        std::snprintf(buffer, sizeof buffer, "%lld:%02lld:%02lld", elapsed / 3600, elapsed / 60 % 60, elapsed % 60);
        s.text(x + 70, 236, buffer, Font::Body, kMuted);
    }
    else if (!in_call(st))
    {
        s.text(x + 70, 236, "Select a voice channel in a server to join it.", Font::Small, kMuted);
    }
    s.text(x + 70, 270, "The call keeps running when you close the app.", Font::Small, kFaint);

    int y = 350;
    if (in_call(st))
    {
        s.text(x + 40, y, "IN THE CALL", Font::Small, kFaint);
        y += 36;
        int shown = 0;
        for (const Participant &p : st.participants)
        {
            if (shown == 5)
                break;
            if (p.speaking)
                s.circle(x + 62.0f, y + 22.0f, 25.0f, kGreen);
            avatar(s, c, x + 40, y, 44, "user", std::to_string(p.id), "", p.name);
            s.text(x + 100, y + 10, ellipsize(p.name, Font::BodyBold, 280), Font::BodyBold, p.muted ? kMuted : kText);
            if (p.deafened)
                icon_headphones(s, x + w - 80, y + 8, 26, kRed, true);
            else if (p.muted)
                icon_mic(s, x + w - 80, y + 8, 26, kRed, true);
            y += 58;
            ++shown;
        }
        if (st.participants.empty())
        {
            s.text(x + 40, y, "Nobody else is here yet.", Font::Body, kMuted);
            y += 40;
        }
    }
    const std::vector<VoiceButton> buttons = voice_buttons(st);
    g.voice_index = std::clamp(g.voice_index, 0, static_cast<int>(buttons.size()) - 1);
    y = kContentH - 40 - static_cast<int>(buttons.size()) * 74;
    for (std::size_t i = 0; i < buttons.size(); ++i)
    {
        const bool focus = static_cast<int>(i) == g.voice_index;
        const VoiceButton &b = buttons[i];
        s.rrect(x + 40, y, w - 80, 62, 16, focus ? (b.id == 2 ? kRed : kAccent) : kBg3);
        const Col color = focus ? kWhite : b.color;
        switch (b.id)
        {
        case 0:
            icon_mic(s, x + 64, y + 16, 30, color, st.muted);
            break;
        case 1:
            icon_headphones(s, x + 64, y + 16, 30, color, st.deafened);
            break;
        case 2:
            icon_hangup(s, x + 64, y + 16, 30, color);
            break;
        case 3:
            icon_speaker(s, x + 64, y + 16, 30, color);
            break;
        default:
            icon_hash(s, x + 66, y + 18, 26, color);
            break;
        }
        s.text(x + 112, y + 18, b.label, Font::BodyBold, color);
        y += 74;
    }
}

void run_voice(Client &c, const State &st)
{
    const std::vector<VoiceButton> buttons = voice_buttons(st);
    switch (buttons[static_cast<std::size_t>(std::clamp(g.voice_index, 0, static_cast<int>(buttons.size()) - 1))].id)
    {
    case 0:
        c.set_mute(!st.muted);
        break;
    case 1:
        c.set_deafen(!st.deafened);
        break;
    case 2:
        c.leave();
        notice("Disconnected from voice");
        break;
    case 3:
        c.join_last();
        notice("Joining your last voice channel\xE2\x80\xA6", kGreen);
        open_call();
        break;
    default:
        g.key_field = 0;
        open_keyboard(KeyMode::VoiceIds);
        break;
    }
}

// ---------------------------------------------------------------- call screen
// The call, full screen as in Discord's apps: a tile for everyone in it,
// and the buttons under them. Circle goes back to the chats while the call
// goes on; Triangle here leaves it.
struct CallTile
{
    std::string user_id;
    std::string name;
    std::string avatar;
    bool me = false;
    bool muted = false;
    bool deafened = false;
    bool speaking = false;
    bool streaming = false;
    bool connected = true;
};

constexpr int kCallMaxTiles = 12;
constexpr int kCallControls = 4;

bool real_voice(const State &st)
{
    return st.voice_engine == "discord";
}

std::vector<CallTile> call_tiles(const State &st)
{
    std::vector<CallTile> tiles;
    CallTile me;
    me.user_id = st.me.id;
    me.name = st.me.name.empty() ? "You" : st.me.name;
    me.avatar = st.me.avatar;
    me.me = true;
    me.muted = st.muted || st.deafened;
    me.deafened = st.deafened;
    tiles.push_back(me);
    const std::string channel = std::to_string(st.call_channel);
    if (st.call_guild != 0)
    {
        // Who Discord says is in the channel.
        for (const VoiceMember &member : st.voice_members)
        {
            if (member.channel != channel || (!st.me.id.empty() && member.user_id == st.me.id))
                continue;
            CallTile tile;
            tile.user_id = member.user_id;
            tile.name = member.name;
            tile.avatar = member.avatar;
            tile.muted = member.muted || member.deafened;
            tile.deafened = member.deafened;
            tile.streaming = member.streaming;
            tiles.push_back(tile);
        }
    }
    else if (const DirectMessage *dm = find_dm(st, channel))
    {
        CallTile tile;
        tile.user_id = dm->group ? dm->id : dm->user_id;
        tile.name = dm->name;
        tile.avatar = dm->group ? std::string() : dm->avatar;
        tile.connected = false; // until they pick up
        tiles.push_back(tile);
    }
    // Who is talking comes from the voice engine.
    if (real_voice(st))
    {
        for (CallTile &tile : tiles)
        {
            for (const Participant &p : st.participants)
            {
                if (!tile.user_id.empty() && std::to_string(p.id) == tile.user_id)
                {
                    tile.speaking = p.speaking;
                    tile.connected = true;
                }
            }
        }
    }
    return tiles;
}

int call_cols(int count)
{
    if (count <= 3)
        return std::max(1, count);
    if (count == 4)
        return 2;
    return count <= 9 ? 3 : 4;
}

std::string call_control_label(const State &st, int control)
{
    switch (control)
    {
    case 0:
        return st.muted ? "Unmute" : "Mute";
    case 1:
        return st.deafened ? "Undeafen" : "Deafen";
    case 2:
        return "Share your screen (not available on the PS5 yet)";
    default:
        return "Leave call";
    }
}

void toggle_mute(Client &c, const State &st)
{
    if (g.demo)
        c.mutable_state().muted = !st.muted;
    else
        c.set_mute(!st.muted);
}

void toggle_deafen(Client &c, const State &st)
{
    if (g.demo)
        c.mutable_state().deafened = !st.deafened;
    else
        c.set_deafen(!st.deafened);
}

void leave_call(Client &c)
{
    if (g.demo)
    {
        State &st = c.mutable_state();
        st.call_state = "idle";
        st.call_channel = 0;
        st.call_since = 0;
    }
    else
    {
        c.leave();
    }
    g.overlay = Overlay::None;
    notice("Left the call");
}

void draw_call_tile(Surface &s, Client &c, const CallTile &t, int x, int y, int w, int h, bool focus, int more)
{
    const Col base = kAvatarColors[hash_of(t.user_id.empty() ? t.name : t.user_id) %
                                   (sizeof kAvatarColors / sizeof kAvatarColors[0])];
    s.rrect(x, y, w, h, 16, mix(0x141519, base, 64));
    if (focus)
        s.rrect_outline(x - 7, y - 7, w + 14, h + 14, 22, 3, kWhite);
    if (more > 0)
    {
        s.text_center(x + w / 2, y + h / 2 - 30, "+" + std::to_string(more), Font::Display, kText);
        return;
    }
    const int size = std::clamp(h * 2 / 5, 56, 168);
    const int ax = x + (w - size) / 2;
    const int ay = y + (h - size) / 2 - h / 16;
    if (t.speaking)
        s.ring(ax + size / 2.0f, ay + size / 2.0f, size / 2.0f + 7.0f, 4.0f, kGreen);
    avatar(s, c, ax, ay, size, "user", t.user_id, t.avatar, t.name);
    if (t.speaking)
        s.rrect_outline(x, y, w, h, 16, 3, kGreen);
    if (!t.connected)
        s.rrect(x, y, w, h, 16, 0x000000, 120);

    std::string label = t.name;
    if (!t.connected)
        label += "  \xC2\xB7  not in the call";
    label = ellipsize(label, Font::Small, std::max(80, w - 140));
    const int icon = t.muted ? 30 : 0;
    const int py = y + h - 50;
    s.rrect(x + 12, py, measure(label, Font::Small) + 28 + icon, 38, 12, 0x000000, 150);
    if (t.deafened)
        icon_headphones(s, x + 24, py + 8, 22, kRed, true);
    else if (t.muted)
        icon_mic(s, x + 24, py + 8, 22, kRed, true);
    s.text(x + 26 + icon, py + 8, label, Font::Small, kText);

    if (t.streaming)
    {
        const int lw = measure("LIVE", Font::Small) + 24;
        s.rrect(x + 14, y + 14, lw, 30, 8, kRed);
        s.text(x + 26, y + 18, "LIVE", Font::Small, kWhite);
        if (focus)
        {
            const int ww = glyph_width(Button::Cross) + 12 + measure("Watch", Font::Small) + 28;
            const int wx = x + w - ww - 12;
            s.rrect(wx, py, ww, 38, 12, 0x000000, 170);
            button_glyph(s, wx + 14, py + 5, Button::Cross);
            s.text(wx + 14 + glyph_width(Button::Cross) + 12, py + 8, "Watch", Font::Small, kText);
        }
    }
}

void draw_call(Surface &s, Client &c, const State &st)
{
    s.vgradient(0, 0, kW, kContentH, 0x0E0F14, 0x030304);
    const bool dm_call = st.call_guild == 0;
    const bool connected = st.call_state == "connected";

    // Top: where, and how long.
    if (dm_call)
        icon_people(s, 52, 30, 30, kMuted);
    else
        icon_speaker(s, 52, 30, 30, kMuted);
    s.text(98, 22, ellipsize(st.call_channel_name.empty() ? "Voice" : st.call_channel_name, Font::Title, 900),
           Font::Title, kText);
    std::string where = "Direct call";
    if (!dm_call)
    {
        const Guild *guild = find_guild(st, std::to_string(st.call_guild));
        where = guild ? guild->name : "Voice channel";
    }
    s.text(98, 58, ellipsize(where, Font::Small, 900), Font::Small, kMuted);
    int right = kW - 52;
    if (connected && st.call_since > 0 && g.unix_now > static_cast<long long>(st.call_since))
    {
        const long long elapsed = g.unix_now - static_cast<long long>(st.call_since);
        char buffer[32];
        std::snprintf(buffer, sizeof buffer, "%lld:%02lld:%02lld", elapsed / 3600, elapsed / 60 % 60, elapsed % 60);
        const int tw = measure(buffer, Font::Body);
        s.text(right - tw, 36, buffer, Font::Body, kMuted);
        right -= tw + 28;
    }
    const bool live = connected && real_voice(st);
    const std::string status = !real_voice(st) ? "Preview call"
                               : connected     ? "Voice connected"
                                               : "Connecting\xE2\x80\xA6";
    const int sw = measure(status, Font::BodyBold);
    s.text(right - sw, 36, status, Font::BodyBold, live ? kGreen : kAmber);
    icon_signal(s, right - sw - 40, 34, 26, live ? kGreen : kAmber);

    int grid_top = 116;
    if (!real_voice(st))
    {
        const std::string text = "Preview call: this build has no voice engine yet, so nobody hears you, "
                                 "and nobody sees you join or gets a call.";
        const int bw = std::min(kW - 160, measure(text, Font::Small) + 84);
        const int bx = (kW - bw) / 2;
        s.rrect(bx, 104, bw, 48, 24, kAmber, 34);
        s.circle(bx + 32.0f, 128.0f, 12.0f, kAmber);
        s.text_center(bx + 32, 117, "!", Font::Small, 0x2A1E00);
        s.text(bx + 56, 116, text, Font::Small, kText);
        grid_top = 176;
    }

    // The people.
    const int controls_y = kContentH - 150;
    const int grid_bottom = controls_y - 40;
    const std::vector<CallTile> tiles = call_tiles(st);
    const int total = static_cast<int>(tiles.size());
    const int count = std::min(total, kCallMaxTiles);
    const int cols = call_cols(count);
    const int rows = (count + cols - 1) / cols;
    const int gap = 18;
    const int area_w = kW - 2 * 80;
    const int area_h = grid_bottom - grid_top;
    int tw = (area_w - (cols - 1) * gap) / cols;
    int th = tw * 9 / 16;
    const int max_th = (area_h - (rows - 1) * gap) / rows;
    if (th > max_th)
    {
        th = max_th;
        tw = th * 16 / 9;
    }
    int ty = grid_top + (area_h - (rows * th + (rows - 1) * gap)) / 2;
    for (int r = 0; r < rows; ++r)
    {
        const int in_row = std::min(cols, count - r * cols);
        int tx = (kW - (in_row * tw + (in_row - 1) * gap)) / 2;
        for (int k = 0; k < in_row; ++k)
        {
            const int index = r * cols + k;
            const int more = index == kCallMaxTiles - 1 && total > kCallMaxTiles ? total - kCallMaxTiles + 1 : 0;
            draw_call_tile(s, c, tiles[static_cast<std::size_t>(index)], tx, ty, tw, th,
                           g.call_row == 0 && g.call_tile == index, more);
            tx += tw + gap;
        }
        ty += th + gap;
    }

    // The buttons: mute, deafen, share screen, leave.
    const int bw = 84;
    const int bh = 76;
    const int leave_w = 132;
    const int bgap = 18;
    const int bar_w = 3 * bw + leave_w + 3 * bgap + 44;
    const int bar_x = (kW - bar_w) / 2;
    s.rrect(bar_x, controls_y, bar_w, bh + 28, 32, 0x15161B, 240);
    int bx = bar_x + 22;
    const int by = controls_y + 14;
    for (int i = 0; i < kCallControls; ++i)
    {
        const bool focus = g.call_row == 1 && g.call_control == i;
        const int w = i == 3 ? leave_w : bw;
        const bool off = (i == 0 && st.muted) || (i == 1 && st.deafened);
        const Col fill = i == 3 ? 0xDA373C : off ? 0x3B2227 : 0x2B2D35;
        s.rrect(bx, by, w, bh, 24, fill);
        if (focus)
            s.rrect_outline(bx - 6, by - 6, w + 12, bh + 12, 28, 3, kWhite);
        const int icon = 34;
        const int ix = bx + (w - icon) / 2;
        const int iy = by + (bh - icon) / 2;
        const Col ink = off ? kRed : kWhite;
        switch (i)
        {
        case 0:
            icon_mic(s, ix, iy, icon, ink, st.muted);
            break;
        case 1:
            icon_headphones(s, ix, iy, icon, ink, st.deafened);
            break;
        case 2:
            icon_screen(s, ix, iy, icon, kFaint);
            break;
        default:
            icon_hangup(s, ix, iy, icon, kWhite);
            break;
        }
        bx += w + bgap;
    }
    std::string label;
    if (g.call_row == 1)
    {
        label = call_control_label(st, g.call_control);
    }
    else if (g.call_tile >= 0 && g.call_tile < count)
    {
        const CallTile &t = tiles[static_cast<std::size_t>(g.call_tile)];
        label = t.streaming ? t.name + " is streaming" : t.me ? t.name + " (you)" : t.name;
    }
    s.text_center(kW / 2, controls_y + bh + 40, label, Font::Small, kMuted);
}

void handle_call(Client &c, const PadState &pad, const State &st)
{
    if (!in_call(st))
    {
        // The join may still be on its way; a call that ended closes this.
        if (pad.circle || g.now - g.call_opened > 4000)
            g.overlay = Overlay::None;
        return;
    }
    if (pad.triangle)
    {
        leave_call(c);
        return;
    }
    if (pad.circle)
    {
        g.overlay = Overlay::None;
        notice("Still in the call: Triangle takes you back to it", kGreen);
        return;
    }
    if (pad.square)
        toggle_mute(c, st);
    const std::vector<CallTile> tiles = call_tiles(st);
    const int count = std::min(static_cast<int>(tiles.size()), kCallMaxTiles);
    const int cols = call_cols(count);
    if (g.call_row == 0)
    {
        g.call_tile = std::clamp(g.call_tile, 0, count - 1);
        if (pad.left && g.call_tile > 0)
            --g.call_tile;
        if (pad.right && g.call_tile + 1 < count)
            ++g.call_tile;
        if (pad.up && g.call_tile >= cols)
            g.call_tile -= cols;
        if (pad.down)
        {
            if (g.call_tile + cols < count)
                g.call_tile += cols;
            else
                g.call_row = 1;
        }
    }
    else
    {
        if (pad.left)
            g.call_control = (g.call_control + kCallControls - 1) % kCallControls;
        if (pad.right)
            g.call_control = (g.call_control + 1) % kCallControls;
        if (pad.up)
            g.call_row = 0;
    }
    if (!pad.cross)
        return;
    if (g.call_row == 1)
    {
        switch (g.call_control)
        {
        case 0:
            toggle_mute(c, st);
            break;
        case 1:
            toggle_deafen(c, st);
            break;
        case 2:
            notice("Sharing your screen from the PS5 isn't possible yet", kAmber);
            break;
        default:
            leave_call(c);
            break;
        }
        return;
    }
    const CallTile &t = tiles[static_cast<std::size_t>(g.call_tile)];
    if (t.streaming)
        notice("Watching streams needs the voice engine, which isn't in this build yet", kAmber);
    else if (!t.connected)
        notice(t.name + " isn't in the call");
}

const char *const kStatuses[4] = {"online", "idle", "dnd", "invisible"};

int settings_count()
{
    return 6; // four statuses, activity panel, log out
}

void draw_settings(Surface &s, Client &c, const State &st)
{
    s.fill(0, 0, kW, kContentH, 0x000000, 160);
    const int w = 760;
    const int h = 760;
    const int x = (kW - w) / 2;
    const int y = (kContentH - h) / 2;
    card(s, x, y, w, h, 24, kBg2);
    card_gradient(s, x, y, w, h, 24, 110, kAccent, kBg2);
    s.circle(x + 92.0f, y + 120.0f, 62.0f, kBg2);
    const std::string name = st.me.name.empty() ? "Not signed in" : st.me.name;
    avatar(s, c, x + 40, y + 68, 104, "user", st.me.id, st.me.avatar, name);
    status_dot(s, x + 40 + 90.0f, y + 68 + 90.0f, 12.0f, st.me.status, kBg2);
    s.text(x + 170, y + 124, ellipsize(name, Font::Heading, w - 200), Font::Heading, kText);
    s.text(x + 172, y + 170, st.me.username.empty() ? "" : "@" + st.me.username, Font::Body, kMuted);

    int iy = y + 220;
    s.text(x + 40, iy, "STATUS", Font::Small, kFaint);
    iy += 32;
    for (int i = 0; i < 4; ++i)
    {
        const bool focus = g.settings_index == i;
        const bool current = st.me.status == kStatuses[i];
        s.rrect(x + 30, iy, w - 60, 54, 12, focus ? kBg4 : kBg2);
        if (focus)
            s.rrect_outline(x + 30, iy, w - 60, 54, 12, 2, kAccent);
        status_dot(s, x + 62.0f, iy + 27.0f, 9.0f, kStatuses[i], focus ? kBg4 : kBg2);
        s.text(x + 90, iy + 14, status_label(kStatuses[i]), Font::BodyBold, kText);
        if (current)
        {
            s.circle(x + w - 66.0f, iy + 27.0f, 11.0f, kAccent);
            s.line(x + w - 72.0f, iy + 27.0f, x + w - 67.0f, iy + 32.0f, 2.5f, kWhite);
            s.line(x + w - 67.0f, iy + 32.0f, x + w - 59.0f, iy + 22.0f, 2.5f, kWhite);
        }
        iy += 60;
    }
    iy += 14;
    s.text(x + 40, iy, "APP", Font::Small, kFaint);
    iy += 32;
    {
        const bool focus = g.settings_index == 4;
        s.rrect(x + 30, iy, w - 60, 54, 12, focus ? kBg4 : kBg2);
        if (focus)
            s.rrect_outline(x + 30, iy, w - 60, 54, 12, 2, kAccent);
        s.text(x + 56, iy + 14, "Show the activity panel", Font::BodyBold, kText);
        const int tx = x + w - 110;
        s.rrect(tx, iy + 13, 56, 28, 14, g.show_right ? kGreen : kBg4);
        s.circle(g.show_right ? tx + 42.0f : tx + 14.0f, iy + 27.0f, 11.0f, kWhite);
        iy += 60;
    }
    {
        const bool focus = g.settings_index == 5;
        s.rrect(x + 30, iy, w - 60, 54, 12, focus ? kRed : kBg2);
        s.text(x + 56, iy + 14, g.confirm_logout ? "Press again to log out" : "Log Out", Font::BodyBold, focus ? kWhite : kRed);
        iy += 60;
    }
    std::string info = "Yapfast PS5";
    if (!st.daemon_version.empty())
        info += "  \xC2\xB7  voice service v" + st.daemon_version;
    info += "  \xC2\xB7  Discord " + std::string(st.gateway == "ready" ? "live" : st.gateway);
    s.text_center(x + w / 2, y + h - 40, info, Font::Small, kFaint);
}

void run_settings(Client &c)
{
    if (g.settings_index < 4)
    {
        if (!g.demo)
            c.set_status(kStatuses[g.settings_index]);
        else
            c.mutable_state().me.status = kStatuses[g.settings_index];
    }
    else if (g.settings_index == 4)
    {
        g.show_right = !g.show_right;
    }
    else if (!g.confirm_logout)
    {
        g.confirm_logout = true;
    }
    else
    {
        g.confirm_logout = false;
        g.overlay = Overlay::None;
        if (g.demo)
        {
            g.demo = false;
            c.mutable_state() = State{};
        }
        else
        {
            c.logout();
        }
        const Clock clock = g.clock;
        g = Ui{};
        g.clock = clock;
        g.started = 1;
    }
}

void draw_pins(Surface &s, Client &c, const State &st)
{
    s.fill(0, 0, kW, kContentH, 0x000000, 160);
    const int w = 960;
    const int h = 820;
    const int x = (kW - w) / 2;
    const int y = (kContentH - h) / 2;
    card(s, x, y, w, h, 24, kBg2);
    icon_pin(s, x + 36, y + 30, 30, kText);
    s.text(x + 80, y + 28, "Pinned Messages", Font::Title, kText);
    s.fill(x, y + 84, w, 1, kLine);
    const std::vector<ChatMessage> &pins = g.demo ? std::vector<ChatMessage>{} : st.pins;
    if (st.pins_loading && !g.demo)
    {
        draw_loading_dots(s, x + w / 2, y + h / 2);
        return;
    }
    if (pins.empty())
    {
        s.text_center(x + w / 2, y + h / 2 - 12, "This channel doesn't have any pinned messages yet.", Font::Body, kMuted);
        return;
    }
    g.pin_index = std::clamp(g.pin_index, 0, static_cast<int>(pins.size()) - 1);
    s.push_clip({x, y + 86, w, h - 100});
    int iy = y + 100;
    for (std::size_t i = static_cast<std::size_t>(std::max(0, g.pin_index - 2)); i < pins.size(); ++i)
    {
        const ChatMessage &m = pins[i];
        const std::vector<std::string> lines = wrap(m.content.empty() ? "Attachment" : m.content, Font::Body, w - 140, 4);
        const int ih = 56 + static_cast<int>(lines.size()) * 29 + 16;
        if (static_cast<int>(i) == g.pin_index)
            s.rrect(x + 18, iy - 6, w - 36, ih, 14, kBg3);
        avatar(s, c, x + 34, iy + 4, 40, "user", m.author_id, m.avatar, m.author);
        const int nw = s.text(x + 90, iy + 2, m.author, Font::BodyBold, kText);
        s.text(x + 90 + nw + 12, iy + 5, time_label(m.timestamp, false), Font::Small, kFaint);
        int ly = iy + 32;
        for (const std::string &line : lines)
        {
            s.text(x + 90, ly, line, Font::Body, kText);
            ly += 29;
        }
        iy += ih + 8;
        if (iy > y + h)
            break;
    }
    s.pop_clip();
}

void draw_toasts(Surface &s, Client &c, const State &st)
{
    int y = 24;
    for (const ShownToast &shown : g.toasts)
    {
        const int w = 440;
        const int x = kW - w - 24;
        const long long left = static_cast<long long>(shown.until) - static_cast<long long>(g.now);
        const int alpha = left < 300 ? static_cast<int>(std::max(0LL, left) * 255 / 300) : 255;
        s.shadow(x, y, w, 88, 16, 24, alpha / 2);
        s.rrect(x, y, w, 88, 16, kBg3, alpha);
        s.rrect(x, y + 14, 4, 60, 2, kAccent, alpha);
        logo(s, x + 20, y + 20, 48);
        s.text(x + 84, y + 16, ellipsize(shown.toast.title, Font::BodyBold, w - 110), Font::BodyBold, kText, alpha);
        s.text(x + 84, y + 46, ellipsize(shown.toast.body, Font::Small, w - 110), Font::Small, kMuted, alpha);
        y += 104;
    }
    (void)c;
    (void)st;
}

// ---------------------------------------------------------------- login
void build_login_background()
{
    Surface temp;
    temp.vgradient(0, 0, kW, kH, 0x15112E, 0x08090D);
    // Soft glows.
    for (int i = 0; i < 2; ++i)
    {
        const float cx = i == 0 ? 1500.0f : 200.0f;
        const float cy = i == 0 ? 160.0f : 980.0f;
        const float r = i == 0 ? 720.0f : 520.0f;
        const Col tint = i == 0 ? kAccent : kAccent2;
        for (int band = 0; band < 18; ++band)
        {
            temp.circle(cx, cy, r * (1.0f - band / 18.0f), tint, 3);
        }
    }
    g.login_background.assign(temp.pixels(), temp.pixels() + static_cast<std::size_t>(kW) * kH);
}

std::string auth_text(const std::string &status)
{
    if (status.empty() || status == "SCAN WITH DISCORD MOBILE")
        return "Waiting for your phone";
    if (status == "CONNECTING")
        return "Connecting to Discord\xE2\x80\xA6";
    if (status.rfind("SCANNED ", 0) == 0)
        return "Scanned by " + status.substr(8) + ": confirm on your phone";
    if (status == "SOLVE CAPTCHA ON PHONE")
        return "Solve the captcha on your phone";
    if (status == "CHECKING CAPTCHA" || status == "CHECKING TOKEN")
        return "Checking with Discord\xE2\x80\xA6";
    if (status == "RESTARTING QR LOGIN")
        return "Discord wants a fresh code: scan again";
    if (status == "OPEN TOKEN PAGE IN BROWSER")
        return "Waiting for the token page";
    if (status == "CANCELLING")
        return "Cancelling\xE2\x80\xA6";
    if (status == "CANCELLED")
        return "Login cancelled";
    if (status == "CHECKING PASSWORD")
        return "Checking your password\xE2\x80\xA6";
    if (status == "ENTER 2FA CODE")
        return "Enter your two-factor code";
    if (status == "WRONG 2FA CODE")
        return "That code didn't work: try again";
    if (status == "CHECKING CODE")
        return "Checking the code\xE2\x80\xA6";
    if (status == "FAILED")
        return "Login failed";
    return status;
}

void draw_login(Surface &s, Client &, const State &st)
{
    if (g.login_background.empty())
        build_login_background();
    std::copy(g.login_background.begin(), g.login_background.end(), s.pixels());

    const int x = 150;
    logo(s, x, 150, 96);
    s.text(x + 124, 150, "Yapfast", Font::Display, kText);
    s.text(x + 128, 220, "for PlayStation 5", Font::Body, kMuted);
    s.text(x, 300, "Your Discord, on the big screen.", Font::Heading, kText);
    s.text(x, 352, "Chat with servers and friends, and keep voice calls running while you play.", Font::Body, kMuted);

    struct Option
    {
        const char *title;
        const char *sub;
    };
    const Option options[4] = {
        {"Scan a QR code", "Open Discord on your phone and scan"},
        {"E-mail and password", "Type them here; captcha and 2FA work too"},
        {"Use a token", "Paste it on a page opened from your phone or PC"},
        {"Explore a preview", "Sample conversations, nothing is sent anywhere"},
    };
    int y = 410;
    for (int i = 0; i < 4; ++i)
    {
        const bool focus = g.login_choice == i && !g.login_flow;
        const int w = 720;
        const int h = 90;
        s.rrect(x, y, w, h, 20, focus ? 0x24204A : 0x15161F, focus ? 255 : 220);
        if (focus)
            s.rrect_outline(x, y, w, h, 20, 3, kAccent);
        s.circle(x + 54.0f, y + 45.0f, 30.0f, focus ? kAccent : kBg4);
        const Col ink = kWhite;
        if (i == 0)
            icon_qr(s, x + 37, y + 28, 34, ink);
        else if (i == 1)
            icon_mail(s, x + 36, y + 27, 36, ink);
        else if (i == 2)
            icon_key(s, x + 35, y + 26, 38, ink, focus ? kAccent : kBg4);
        else
            icon_eye(s, x + 35, y + 26, 38, ink, focus ? kAccent : kBg4);
        s.text(x + 104, y + 18, options[i].title, Font::Title, kText);
        s.text(x + 104, y + 54, options[i].sub, Font::Small, kMuted);
        icon_chevron(s, x + w - 32.0f, y + 45.0f, 14.0f, false, focus ? kText : kFaint);
        y += 102;
    }
    // Warning
    s.rrect(x, y + 14, 720, 92, 16, kAmber, 26);
    s.rrect(x, y + 14, 5, 92, 2, kAmber);
    s.circle(x + 40.0f, y + 60.0f, 15.0f, kAmber);
    s.text_center(x + 40, y + 47, "!", Font::BodyBold, 0x2A1E00);
    s.text(x + 72, y + 30, "Discord doesn't allow third-party apps on personal", Font::Body, kText);
    s.text(x + 72, y + 60, "accounts. Linking can put your account at risk.", Font::Body, kText);

    // Right: QR or explanation.
    const int cx = 1060;
    const int cw = 700;
    card(s, cx, 150, cw, 760, 28, 0x141522);
    const bool token_page = st.auth_status == "OPEN TOKEN PAGE IN BROWSER";
    const bool captcha = st.auth_status == "SOLVE CAPTCHA ON PHONE" || st.auth_status == "CHECKING CAPTCHA";
    const bool qr = st.qr_width > 0 && st.qr_bits.size() >= static_cast<std::size_t>(st.qr_width) * st.qr_width;
    if (g.login_flow || qr)
    {
        const bool password = g.login_password && !token_page;
        const bool two_factor = st.auth_status == "ENTER 2FA CODE" || st.auth_status == "WRONG 2FA CODE";
        s.text(cx + 50, 196,
               token_page ? "Paste your token"
               : captcha  ? "Solve the captcha"
               : password ? "Log in with e-mail"
                          : "Log in with QR code",
               Font::Heading, kText);
        s.text(cx + 50, 248,
               ellipsize(token_page ? "Scan to open the token page, paste, submit."
                         : captcha  ? "Scan to open the captcha on your phone."
                         : password ? g.login_email
                                    : "Discord app \xE2\x86\x92 Settings \xE2\x86\x92 Scan QR Code",
                         Font::Body, cw - 100),
               Font::Body, kMuted);
        if (two_factor && !qr)
        {
            const bool wrong = st.auth_status == "WRONG 2FA CODE";
            const Col tone = wrong ? kRed : kAccent;
            const Col disc = mix(0x141522, tone, 110);
            s.circle(cx + cw / 2.0f, 420.0f, 58.0f, disc);
            icon_key(s, cx + cw / 2 - 26, 394, 52, kWhite, disc);
            s.text_center(cx + cw / 2, 504, wrong ? "That code didn't work" : "Two-factor code needed", Font::Heading,
                          wrong ? kRed : kText);
            s.text_center(cx + cw / 2, 560, "Open your authenticator app and enter the", Font::Body, kMuted);
            s.text_center(cx + cw / 2, 592, "6-digit code, or one of your backup codes.", Font::Body, kMuted);
            const int bw = glyph_width(Button::Cross) + 14 + measure("Enter code", Font::BodyBold) + 48;
            const int bx = cx + (cw - bw) / 2;
            s.rrect(bx, 650, bw, 60, 30, kAccent);
            button_glyph(s, bx + 24, 664, Button::Cross);
            s.text(bx + 24 + glyph_width(Button::Cross) + 14, 666, "Enter code", Font::BodyBold, kWhite);
            button_glyph(s, cx + cw / 2 - 70, 850, Button::Circle);
            s.text(cx + cw / 2 - 30, 854, "Cancel", Font::Body, kMuted);
            return;
        }
        if (qr)
        {
            const int module = std::max(4, std::min(12, 400 / static_cast<int>(st.qr_width + 8)));
            const int quiet = 4 * module;
            const int side = static_cast<int>(st.qr_width) * module + quiet * 2;
            const int ox = cx + (cw - side) / 2;
            const int oy = 310;
            s.rrect(ox - 12, oy - 12, side + 24, side + 24, 24, kWhite);
            for (unsigned row = 0; row < st.qr_width; ++row)
            {
                for (unsigned col = 0; col < st.qr_width; ++col)
                {
                    if (st.qr_bits[row * st.qr_width + col] == '1')
                        s.fill(ox + quiet + static_cast<int>(col) * module, oy + quiet + static_cast<int>(row) * module,
                               module, module, 0x0B0B12);
                }
            }
            const int info = oy + side + 30;
            s.text_center(cx + cw / 2, info, auth_text(st.auth_status), Font::BodyBold, kGreen);
            if (!st.auth_url.empty())
                s.text_center(cx + cw / 2, info + 36, ellipsize(st.auth_url, Font::Small, cw - 80), Font::Small, kFaint);
        }
        else
        {
            draw_loading_dots(s, cx + cw / 2, 520);
            const std::string status = st.auth_status.empty() ? "Preparing login\xE2\x80\xA6" : auth_text(st.auth_status);
            s.text_center(cx + cw / 2, 560, status, Font::BodyBold, st.auth_status == "FAILED" ? kRed : kAmber);
            if (!st.last_error.empty())
            {
                const std::vector<std::string> lines = wrap(st.last_error, Font::Body, cw - 120, 3);
                int ly = 610;
                for (const std::string &line : lines)
                {
                    s.text_center(cx + cw / 2, ly, line, Font::Body, kMuted);
                    ly += 30;
                }
            }
        }
        button_glyph(s, cx + cw / 2 - 70, 850, Button::Circle);
        s.text(cx + cw / 2 - 30, 854, "Cancel", Font::Body, kMuted);
    }
    else
    {
        s.text(cx + 50, 196, "How it works", Font::Heading, kText);
        const char *steps[3][2] = {
            {"Start the voice service", "Load yapvoice-daemon.elf with your payload loader."},
            {"Link your account", "Scan the QR code with the Discord app on your phone."},
            {"Play and talk", "Close the app or start a game: calls keep running."},
        };
        int sy = 290;
        for (int i = 0; i < 3; ++i)
        {
            s.circle(cx + 78.0f, sy + 28.0f, 26.0f, i == 0 && !st.linked ? kAmber : kAccent);
            s.text_center(cx + 78, sy + 14, std::to_string(i + 1), Font::BodyBold, kWhite);
            s.text(cx + 126, sy + 2, steps[i][0], Font::Title, kText);
            s.text(cx + 126, sy + 38, steps[i][1], Font::Small, kMuted);
            sy += 120;
        }
        const bool online = st.linked;
        s.rrect(cx + 50, 700, cw - 100, 70, 16, online ? kGreen : kRed, 30);
        s.circle(cx + 86.0f, 735.0f, 8.0f, online ? kGreen : kRed);
        s.text(cx + 110, 722, online ? "Voice service is running" : st.outdated ? "Voice service needs an update"
                                                                                : "Voice service is not running yet",
               Font::BodyBold, online ? kGreen : kRed);
    }
}

// The daemon's login trace: the newest lines under the login screen, or the
// whole of it on Triangle, to find out on the console why a login fails.
void draw_auth_log(Surface &s, const State &st)
{
    if (st.auth_log.empty())
        return;
    const int line_h = 26;
    if (!g.show_auth_log)
    {
        const int x = 150;
        const int y = 928;
        const int count = std::min<int>(3, static_cast<int>(st.auth_log.size()));
        s.rrect(x - 16, y - 10, 1640, count * line_h + 20, 14, 0x000000, 120);
        for (int i = 0; i < count; ++i)
        {
            const std::string &line = st.auth_log[st.auth_log.size() - count + i];
            const bool bad = line.find("FAIL") != std::string::npos || line.find("ERROR") != std::string::npos ||
                             line.find("REFUSED") != std::string::npos || line.find("TIMED OUT") != std::string::npos;
            s.text(x, y + i * line_h, ellipsize(line, Font::Small, 1600), Font::Small, bad ? kRed : kFaint);
        }
        return;
    }
    s.fill(0, 0, kWidth, 1028, 0x05060A, 250);
    s.text(60, 30, "Login log", Font::Heading, kText);
    s.text(60, 80, "Also saved in /data/yapfast/yapvoice.log. Right stick scrolls, Triangle closes.", Font::Small, kMuted);
    std::vector<std::string> lines;
    for (const std::string &entry : st.auth_log)
    {
        for (std::string &part : wrap(entry, Font::Small, 1790, 4))
            lines.push_back(std::move(part));
    }
    const int rows = (1010 - 120) / line_h;
    const int total = static_cast<int>(lines.size());
    g.auth_log_scroll = std::clamp(g.auth_log_scroll, 0, std::max(0, total - rows));
    const int last = total - g.auth_log_scroll;
    const int first = std::max(0, last - rows);
    int y = 120;
    for (int i = first; i < last; ++i)
    {
        const std::string &line = lines[i];
        Col ink = kText;
        if (line.find("FAIL") != std::string::npos || line.find("ERROR") != std::string::npos ||
            line.find("REFUSED") != std::string::npos || line.find("TIMED OUT") != std::string::npos ||
            line.find("CLOSE") != std::string::npos)
            ink = kRed;
        else if (line.find("PHONE says") != std::string::npos || line.find("hCaptcha") != std::string::npos)
            ink = kAmber;
        else if (line.find("LINKED") != std::string::npos || line.find("step ") != std::string::npos)
            ink = kGreen;
        s.text(60, y, line, Font::Small, ink);
        y += line_h;
    }
}

void handle_login(Client &c, const PadState &pad, const State &st)
{
    if (pad.triangle && !st.auth_log.empty())
    {
        g.show_auth_log = !g.show_auth_log;
        g.auth_log_scroll = 0;
        return;
    }
    if (g.show_auth_log)
    {
        if (pad.scroll != 0)
            g.auth_log_scroll += pad.scroll < 0 ? 3 : -3;
        if (pad.up)
            g.auth_log_scroll += 1;
        if (pad.down)
            g.auth_log_scroll = std::max(0, g.auth_log_scroll - 1);
        if (pad.circle)
            g.show_auth_log = false;
        return;
    }
    const bool qr = st.qr_width > 0;
    if (g.login_flow || qr)
    {
        if (st.auth_status == "FAILED" || st.auth_status == "CANCELLED")
        {
            if (pad.circle || pad.cross)
            {
                g.login_flow = false;
                c.mutable_state().auth_status.clear();
                c.mutable_state().last_error.clear();
            }
            return;
        }
        if (pad.cross && (st.auth_status == "ENTER 2FA CODE" || st.auth_status == "WRONG 2FA CODE"))
        {
            open_keyboard(KeyMode::Mfa);
            return;
        }
        if (pad.circle)
        {
            c.cancel_discord_link();
            g.login_flow = false;
        }
        return;
    }
    if (pad.up)
        g.login_choice = (g.login_choice + 3) % 4;
    if (pad.down)
        g.login_choice = (g.login_choice + 1) % 4;
    if (pad.cross)
    {
        g.login_password = false;
        if (g.login_choice == 0)
        {
            g.login_flow = true;
            c.link_discord();
        }
        else if (g.login_choice == 1)
        {
            open_keyboard(KeyMode::Email);
        }
        else if (g.login_choice == 2)
        {
            g.login_flow = true;
            c.link_discord_token_page();
        }
        else
        {
            g.demo = true;
            fill_demo(c.mutable_state(), g.unix_now);
            g.zone = Zone::Main;
            select_guild(c, c.state(), 0);
            open_channel(c, "2001", false);
        }
    }
}

// ---------------------------------------------------------------- main input
void move_message(const State &st, int delta, Client &c)
{
    if (st.messages.empty())
        return;
    const int count = static_cast<int>(st.messages.size());
    int index = g.sel_msg.empty() ? count : message_index(st, g.sel_msg);
    if (index < 0)
        index = count;
    index = std::clamp(index + delta, 0, count);
    g.sel_msg = index >= count ? std::string{} : st.messages[static_cast<std::size_t>(index)].id;
    if (index == 0 && st.messages_more && !g.demo)
        c.request_older(g.channel, st.messages.front().id);
}

void handle_main(Client &c, const PadState &pad, const State &st)
{
    // Global
    if (pad.l1 || pad.r1)
    {
        const int count = rail_count(st) - 1; // without settings
        int index = g.guild.empty() ? 0 : g.rail_index;
        index = (index + (pad.r1 ? 1 : count - 1)) % std::max(1, count);
        g.rail_index = index;
        if (index == 0)
            select_home(c);
        else
            select_guild(c, st, index - 1);
    }
    if (pad.l2 || pad.r2)
    {
        const std::vector<Row> rows = sidebar_rows(st);
        if (!rows.empty())
        {
            int index = g.side_index;
            for (std::size_t step = 0; step < rows.size(); ++step)
            {
                index = (index + (pad.r2 ? 1 : static_cast<int>(rows.size()) - 1)) % static_cast<int>(rows.size());
                const Row &row = rows[static_cast<std::size_t>(index)];
                if (row.kind == RowKind::Dm ||
                    (row.kind == RowKind::Channel && !st.channels[static_cast<std::size_t>(row.index)].voice()))
                    break;
            }
            g.side_index = index;
            const Row &row = rows[static_cast<std::size_t>(index)];
            if (row.kind == RowKind::Dm)
                open_channel(c, st.dms[static_cast<std::size_t>(row.index)].id, true);
            else if (row.kind == RowKind::Channel && !st.channels[static_cast<std::size_t>(row.index)].voice())
                open_channel(c, st.channels[static_cast<std::size_t>(row.index)].id, false);
        }
    }
    if (pad.triangle)
    {
        // In a call: back to it (and Triangle there leaves). In a direct
        // message: call it. Elsewhere: the voice panel.
        if (in_call(st))
            open_call();
        else if (g.channel_dm && !g.channel.empty())
            start_dm_call(c, st);
        else
        {
            g.overlay = Overlay::Voice;
            g.voice_index = 0;
        }
        return;
    }
    if (pad.square && in_call(st) && !(g.zone == Zone::Main && g.guild.empty() && !g.channel_dm))
        toggle_mute(c, st);
    if (pad.r3)
        g.show_right = !g.show_right;
    if (pad.touchpad)
    {
        g.overlay = Overlay::Settings;
        g.settings_index = 0;
        return;
    }
    if (pad.options && !g.channel.empty())
    {
        g.reply_to.clear();
        open_keyboard(KeyMode::Message);
        return;
    }

    switch (g.zone)
    {
    case Zone::Rail:
    {
        const int count = rail_count(st);
        if (pad.up)
            g.rail_index = (g.rail_index + count - 1) % count;
        if (pad.down)
            g.rail_index = (g.rail_index + 1) % count;
        if (pad.right)
            g.zone = Zone::Sidebar;
        if (pad.cross)
            activate_rail(c, st, g.rail_index);
        break;
    }
    case Zone::Sidebar:
    {
        const std::vector<Row> rows = sidebar_rows(st);
        if (pad.up || pad.down)
        {
            int index = g.side_index;
            for (std::size_t step = 0; step < rows.size(); ++step)
            {
                index += pad.down ? 1 : -1;
                if (index < 0 || index >= static_cast<int>(rows.size()))
                {
                    index = g.side_index;
                    break;
                }
                if (rows[static_cast<std::size_t>(index)].selectable)
                    break;
            }
            g.side_index = index;
        }
        if (pad.left || pad.circle)
        {
            g.zone = Zone::Rail;
            g.rail_index = g.guild.empty() ? 0 : g.rail_index;
        }
        if (pad.right && (!g.channel.empty() || g.guild.empty()))
            g.zone = Zone::Main;
        if (pad.cross && g.side_index >= 0 && g.side_index < static_cast<int>(rows.size()))
        {
            const Row &row = rows[static_cast<std::size_t>(g.side_index)];
            switch (row.kind)
            {
            case RowKind::Friends:
                g.channel.clear();
                g.channel_dm = false;
                g.home = HomeMode::Friends;
                g.zone = Zone::Main;
                if (!g.demo)
                    c.request_friends();
                break;
            case RowKind::Dm:
                open_channel(c, st.dms[static_cast<std::size_t>(row.index)].id, true);
                g.zone = Zone::Main;
                break;
            case RowKind::Category:
            {
                const std::string &id = st.channels[static_cast<std::size_t>(row.index)].id;
                if (!g.collapsed.erase(id))
                    g.collapsed.insert(id);
                break;
            }
            case RowKind::Channel:
            {
                const Channel &channel = st.channels[static_cast<std::size_t>(row.index)];
                if (channel.voice())
                    join_voice(c, channel);
                else
                {
                    open_channel(c, channel.id, false);
                    g.zone = Zone::Main;
                }
                break;
            }
            default:
                break;
            }
        }
        break;
    }
    case Zone::Main:
    {
        if (g.guild.empty() && !g.channel_dm)
        {
            // Friends page.
            const std::vector<const Friend *> list = friend_list(st);
            if (pad.up)
                g.friend_index = std::max(0, g.friend_index - 1);
            if (pad.down)
                g.friend_index = std::min(static_cast<int>(list.size()) - 1, g.friend_index + 1);
            if (pad.right)
            {
                g.friend_tab = (g.friend_tab + 1) % 3;
                g.friend_index = 0;
            }
            if (pad.left)
            {
                if (g.friend_tab == 0)
                    g.zone = Zone::Sidebar;
                else
                {
                    g.friend_tab -= 1;
                    g.friend_index = 0;
                }
            }
            if (pad.circle)
                g.zone = Zone::Sidebar;
            if ((pad.cross || pad.square) && !list.empty() && g.friend_index >= 0)
            {
                const Friend &f = *list[static_cast<std::size_t>(g.friend_index)];
                if (f.kind == FriendKind::Incoming && !g.demo)
                {
                    c.accept_friend(f.user_id, pad.cross);
                    notice(pad.cross ? "Friend request accepted" : "Friend request ignored", kGreen);
                }
                else if (f.kind == FriendKind::Friend && pad.cross)
                {
                    const DirectMessage *existing = nullptr;
                    for (const DirectMessage &dm : st.dms)
                        if (dm.user_id == f.user_id && !dm.group)
                            existing = &dm;
                    if (existing)
                        open_channel(c, existing->id, true);
                    else if (!g.demo)
                        c.open_dm(f.user_id);
                }
            }
            break;
        }
        if (pad.up)
            move_message(st, -1, c);
        if (pad.down)
            move_message(st, 1, c);
        if (pad.scroll != 0)
            move_message(st, pad.scroll * 3, c);
        if (pad.left || pad.circle)
        {
            if (pad.circle && !g.sel_msg.empty())
                g.sel_msg.clear();
            else
                g.zone = Zone::Sidebar;
        }
        if (pad.cross)
        {
            if (g.sel_msg.empty())
            {
                g.reply_to.clear();
                open_keyboard(KeyMode::Message);
            }
            else
            {
                g.action_msg = g.sel_msg;
                g.action_index = 0;
                g.emoji_index = 0;
                g.confirm_delete = false;
                g.overlay = Overlay::Actions;
            }
        }
        break;
    }
    }
}

void handle_overlay(Client &c, const PadState &pad, const State &st)
{
    switch (g.overlay)
    {
    case Overlay::Keyboard:
        handle_keyboard(c, pad);
        break;
    case Overlay::Actions:
    {
        const ChatMessage *m = find_message(st, g.action_msg);
        if (!m || pad.circle)
        {
            g.overlay = Overlay::None;
            break;
        }
        const int count = static_cast<int>(action_items(*m).size());
        if (pad.up)
        {
            g.action_index = (g.action_index + count - 1) % count;
            g.confirm_delete = false;
        }
        if (pad.down)
        {
            g.action_index = (g.action_index + 1) % count;
            g.confirm_delete = false;
        }
        if (g.action_index == 0 && pad.left)
            g.emoji_index = (g.emoji_index + kQuickEmojiCount - 1) % kQuickEmojiCount;
        if (g.action_index == 0 && pad.right)
            g.emoji_index = (g.emoji_index + 1) % kQuickEmojiCount;
        if (pad.cross)
            run_action(c, st);
        break;
    }
    case Overlay::Voice:
    {
        const int count = static_cast<int>(voice_buttons(st).size());
        if (pad.up)
            g.voice_index = (g.voice_index + count - 1) % count;
        if (pad.down)
            g.voice_index = (g.voice_index + 1) % count;
        if (pad.square && in_call(st))
            c.set_mute(!st.muted);
        if (pad.cross)
            run_voice(c, st);
        if (pad.circle || pad.triangle)
            g.overlay = Overlay::None;
        break;
    }
    case Overlay::Settings:
        if (pad.up)
        {
            g.settings_index = (g.settings_index + settings_count() - 1) % settings_count();
            g.confirm_logout = false;
        }
        if (pad.down)
        {
            g.settings_index = (g.settings_index + 1) % settings_count();
            g.confirm_logout = false;
        }
        if (pad.cross)
            run_settings(c);
        if (pad.circle || pad.touchpad)
            g.overlay = Overlay::None;
        break;
    case Overlay::Call:
        handle_call(c, pad, st);
        break;
    case Overlay::Pins:
        if (pad.up)
            g.pin_index = std::max(0, g.pin_index - 1);
        if (pad.down)
            g.pin_index += 1;
        if (pad.circle || pad.cross)
            g.overlay = Overlay::None;
        break;
    case Overlay::None:
        break;
    }
}

// ---------------------------------------------------------------- per-frame upkeep
void upkeep(Client &c, const State &st)
{
    // A DM the daemon opened for us.
    if (!st.open_channel.empty())
    {
        const std::string id = st.open_channel;
        c.mutable_state().open_channel.clear();
        g.guild.clear();
        g.rail_index = 0;
        open_channel(c, id, true);
        g.zone = Zone::Main;
    }
    // Pick a channel once a server's channels arrive.
    if (!g.guild.empty() && g.channel.empty() && st.channels_guild == g.guild && !st.channels.empty() && !st.channels_loading)
    {
        std::string pick;
        const auto remembered = g.last_channel.find(g.guild);
        if (remembered != g.last_channel.end() && find_channel(st, remembered->second))
            pick = remembered->second;
        for (const Channel &channel : st.channels)
        {
            if (!pick.empty())
                break;
            if (channel.kind == ChannelKind::Text || channel.kind == ChannelKind::News)
                pick = channel.id;
        }
        if (!pick.empty())
        {
            open_channel(c, pick, false);
            const std::vector<Row> rows = sidebar_rows(st);
            for (std::size_t i = 0; i < rows.size(); ++i)
                if (rows[i].kind == RowKind::Channel && st.channels[static_cast<std::size_t>(rows[i].index)].id == pick)
                    g.side_index = static_cast<int>(i);
        }
    }
    if (g.demo)
        return;
    // Live sessions push messages; without one, poll the open channel.
    if (!g.channel.empty() && st.discord_linked)
    {
        const unsigned long long every = st.gateway == "ready" ? 60000 : 5000;
        if (g.now - g.last_poll >= every)
        {
            g.last_poll = g.now;
            c.request_messages(g.channel);
        }
        if (!st.messages.empty() && st.messages_channel == g.channel && !st.messages_loading)
        {
            const std::string &latest = st.messages.back().id;
            if (latest != g.acked_message)
            {
                g.acked_message = latest;
                c.ack(g.channel, latest);
            }
        }
    }
    // Toasts from the daemon, except for the conversation already on screen.
    for (const Toast &toast : st.toasts)
    {
        if (toast.channel == g.channel && g.zone == Zone::Main)
            continue;
        g.toasts.push_back({toast, g.now + 5000});
    }
    c.mutable_state().toasts.clear();
}
} // namespace

void init(Client &client, Clock clock)
{
    g = Ui{};
    g.clock = clock;
    (void)client;
}

void frame(Client &c, const PadState &pad, Surface &s, unsigned long long now_ms, long long unix_now)
{
    g.now = now_ms;
    g.unix_now = unix_now;
    if (g.started == 0)
        g.started = now_ms;
    const State &st = c.state();

    g.toasts.erase(std::remove_if(g.toasts.begin(), g.toasts.end(), [](const ShownToast &t) { return t.until <= g.now; }),
                   g.toasts.end());
    if (g.toasts.size() > 3)
        g.toasts.erase(g.toasts.begin(), g.toasts.end() - 3);

    const bool linked = st.discord_linked || g.demo;
    if (!linked && g.overlay != Overlay::Keyboard)
    {
        // Leaving the app's screens after a log out.
        g.overlay = Overlay::None;
    }
    if (linked && g.login_flow)
        g.login_flow = false;

    if (g.overlay != Overlay::None)
        handle_overlay(c, pad, st);
    else if (!linked)
        handle_login(c, pad, st);
    else
        handle_main(c, pad, st);
    upkeep(c, c.state());

    const State &now_state = c.state();
    if (!linked && !(g.overlay == Overlay::Keyboard))
    {
        draw_login(s, c, now_state);
        draw_auth_log(s, now_state);
        draw_footer(s, now_state);
        return;
    }
    if (!linked)
    {
        draw_login(s, c, now_state);
        draw_keyboard(s, now_state);
        draw_footer(s, now_state);
        return;
    }
    if (g.overlay == Overlay::Call)
    {
        draw_call(s, c, now_state);
        draw_toasts(s, c, now_state);
        draw_footer(s, now_state);
        return;
    }
    s.clear(kBg2);
    draw_rail(s, c, now_state);
    draw_sidebar(s, c, now_state);
    if (g.guild.empty() && !g.channel_dm)
    {
        draw_header(s, now_state);
        draw_friends(s, c, now_state);
    }
    else if (g.channel.empty())
    {
        s.fill(kMainX, 0, main_width(), kContentH, kBg2);
        draw_loading_dots(s, kMainX + main_width() / 2, kContentH / 2);
    }
    else
    {
        draw_messages(s, c, now_state);
        draw_header(s, now_state);
        draw_composer(s, now_state);
    }
    draw_right(s, c, now_state);
    switch (g.overlay)
    {
    case Overlay::Keyboard:
        draw_keyboard(s, now_state);
        break;
    case Overlay::Actions:
        draw_actions(s, c, now_state);
        break;
    case Overlay::Voice:
        draw_voice(s, c, now_state);
        break;
    case Overlay::Settings:
        draw_settings(s, c, now_state);
        break;
    case Overlay::Pins:
        draw_pins(s, c, now_state);
        break;
    case Overlay::Call:
    case Overlay::None:
        break;
    }
    draw_toasts(s, c, now_state);
    draw_footer(s, now_state);
}

void fill_demo(State &st, long long unix_now)
{
    const auto iso = [&](long long ago) {
        const long long t = unix_now - ago;
        int y;
        unsigned m, d;
        civil_from_days(t / 86400, y, m, d);
        char buffer[40];
        std::snprintf(buffer, sizeof buffer, "%04d-%02u-%02uT%02lld:%02lld:%02lld.000000+00:00", y, m, d, t % 86400 / 3600,
                      t % 3600 / 60, t % 60);
        return std::string(buffer);
    };
    st.discord_linked = true;
    st.gateway = "ready";
    st.me = {"1", "Benni", "benni", "", "online"};
    st.guilds = {{"101", "Night Owls", "", false, 0},   {"102", "Rocket League EU", "", true, 2},
                 {"103", "Indie Dev Hub", "", true, 0}, {"104", "Fortnite Squad", "", false, 0},
                 {"105", "Study Group", "", false, 0},  {"106", "Music Lounge", "", true, 0}};
    st.guilds_loaded = true;
    st.channels_guild = "101";
    st.channels = {
        {"2000", "Information", ChannelKind::Category, "", false, 0, ""},
        {"2010", "announcements", ChannelKind::News, "2000", false, 0, "News from the owls"},
        {"2011", "rules", ChannelKind::Text, "2000", false, 0, ""},
        {"2100", "Text Channels", ChannelKind::Category, "", false, 0, ""},
        {"2001", "general", ChannelKind::Text, "2100", false, 0, "Hang out, plan the next session, share clips"},
        {"2002", "clips-and-screens", ChannelKind::Text, "2100", true, 0, ""},
        {"2003", "looking-for-group", ChannelKind::Text, "2100", true, 3, ""},
        {"2004", "off-topic", ChannelKind::Text, "2100", false, 0, ""},
        {"2200", "Voice Channels", ChannelKind::Category, "", false, 0, ""},
        {"2201", "Lounge", ChannelKind::Voice, "2200", false, 0, ""},
        {"2202", "Ranked Grind", ChannelKind::Voice, "2200", false, 0, ""},
        {"2203", "AFK", ChannelKind::Voice, "2200", false, 0, ""},
    };
    st.voice_members = {{"2201", "11", "Mara", "", false, false, false},
                        {"2201", "12", "Alex", "", true, false, true},
                        {"2202", "13", "Jonas", "", false, true, false}};
    st.messages_channel = "2001";
    st.messages_more = false;
    st.messages = {
        {"30001", "11", "Mara", "", iso(7200), "Who's up for a few rounds tonight?", false, false, false, false, false, "", "", {}, {}},
        {"30002", "12", "Alex", "", iso(7000), "Count me in! I finally hit Diamond yesterday \xF0\x9F\x8E\x89", false, false, false, false, false, "", "", {}, {{"\xF0\x9F\x8E\x89", 4, false}, {"\xF0\x9F\x94\xA5", 2, true}}},
        {"30003", "12", "Alex", "", iso(6950), "Also, does anyone have the replay from Sunday? The overtime goal was unreal.", false, false, false, false, false, "", "", {}, {}},
        {"30004", "13", "Jonas", "", iso(5400), "Uploaded it here, the camera angle at 2:14 is perfect", false, false, false, false, false, "", "", {"overtime-goal.mp4"}, {}},
        {"30005", "1", "Benni", "", iso(3600), "Sieht super aus! I'm on the PS5 tonight, voice works right from the app now.", true, true, false, false, false, "", "", {}, {{"\xF0\x9F\x91\x8D", 3, false}}},
        {"30006", "11", "Mara", "", iso(1200), "@Benni perfect, meet in Lounge at 20:00?", false, false, false, false, true, "Benni", "Sieht super aus! I'm on the PS5 tonight\xE2\x80\xA6", {}, {}},
        {"30007", "14", "Lea", "", iso(300), "I'll bring snacks. And this time nobody steals my boost pads.", false, false, false, false, false, "", "", {}, {{"\xF0\x9F\x98\x82", 5, false}}},
    };
    st.messages_revision = 1;
    st.typing["2001"] = {{"12", "Alex", ~0ull}};
    st.dms = {{"4001", "Mara", "11", "", "online", true, 1, false},
              {"4002", "Alex", "12", "", "dnd", false, 0, false},
              {"4003", "Squad Chat", "", "", "", false, 0, true},
              {"4004", "Jonas", "13", "", "idle", false, 0, false},
              {"4005", "Lea", "14", "", "offline", false, 0, false}};
    st.dms_loaded = true;
    st.friends = {{"11", "Mara", "mara.gg", "", FriendKind::Friend, "online"},
                  {"12", "Alex", "alexplays", "", FriendKind::Friend, "dnd"},
                  {"13", "Jonas", "jonas_k", "", FriendKind::Friend, "idle"},
                  {"14", "Lea", "lea", "", FriendKind::Friend, "offline"},
                  {"15", "Tom", "tomtom", "", FriendKind::Incoming, "online"}};
    st.friends_loaded = true;
    st.linked = true;
    st.daemon_version = "0.2.0";
}

void preview_scene(Client &c, const char *scene)
{
    State &st = c.mutable_state();
    const std::string name = scene;
    g.demo = false;
    g.show_auth_log = false;
    if (name == "login")
    {
        st = State{};
        st.linked = true;
        g.login_choice = 0;
        return;
    }
    if (name == "login-qr" || name == "login-log")
    {
        st = State{};
        st.linked = true;
        st.auth_status = "SCAN WITH DISCORD MOBILE";
        st.auth_url = "https://discord.com/ra/x9Q2mRb7cKpL0aVnZtWy";
        st.qr_width = 33;
        st.qr_bits.clear();
        for (unsigned i = 0; i < 33u * 33u; ++i)
        {
            const unsigned r = i / 33, col = i % 33;
            const bool finder = (r < 7 && col < 7) || (r < 7 && col > 25) || (r > 25 && col < 7);
            const bool ring = finder && ((r % 26 == 0 || r % 26 == 6 || col % 26 == 0 || col % 26 == 6) ||
                                         ((r % 26) >= 2 && (r % 26) <= 4 && (col % 26) >= 2 && (col % 26) <= 4));
            st.qr_bits.push_back(finder ? (ring ? '1' : '0') : ((hash_of(std::to_string(i)) & 3) == 0 ? '1' : '0'));
        }
        st.auth_log = {
            "+0.0s ===== QR login started =====",
            "+0.0s daemon 0.1.0 build 1a2b3c4 on console",
            "+0.1s dns remote-auth-gateway.discord.gg -> 162.159.133.234 in 21 ms",
            "+0.4s <- discord.com/app HTTP 200 server=cloudflare set-cookie[__dcfduid,__sdcfduid]",
            "+1.9s step 4/6: QR code shown, waiting for the phone to scan",
            "+24.6s <- pending_ticket: {\"encrypted_user_payload\":\"<344 chars>\",\"op\":\"pending_ticket\"}",
            "+31.2s Discord wants hCaptcha: sitekey a9b5fb07 errors [\"captcha-required\"] rqdata 412 chars",
            "+48.0s PHONE says: hcaptcha error: invalid-data",
            "+48.1s POST FAILED after 20011 ms: error sending request: connection reset",
        };
        g.show_auth_log = name == "login-log";
        g.login_flow = true;
        return;
    }
    fill_demo(st, g.unix_now == 0 ? 1765130400 : g.unix_now);
    st.call_state = "idle";
    g.guild = "101";
    g.rail_index = 1;
    g.channel = "2001";
    g.channel_dm = false;
    g.zone = Zone::Main;
    if (name == "call" || name == "call-dm")
    {
        g.demo = true;
        st.me = {"1", "Benni", "benni", "", "online"};
        if (name == "call")
        {
            st.voice_engine = "discord";
            st.call_state = "connected";
            st.call_channel_name = "Lounge";
            st.call_guild = 101;
            st.call_channel = 2201;
            st.voice_members.push_back({"2201", "13", "Jonas", "", false, true, false});
            st.participants = {{11, "Mara", false, false, true, 100}, {12, "Alex", false, false, false, 100}};
            for (VoiceMember &m : st.voice_members)
                if (m.user_id == "12")
                    m.streaming = true;
        }
        else
        {
            st.voice_engine = "mock";
            st.call_state = "connected";
            st.call_channel_name = "Mara";
            st.call_guild = 0;
            st.call_channel = 4001;
        }
        st.call_since = static_cast<unsigned long long>((g.unix_now == 0 ? 1765130400 : g.unix_now) - 754);
        open_call();
        g.call_row = name == "call" ? 0 : 1;
        g.call_tile = 2;
        return;
    }
    if (name == "login-2fa")
    {
        st = State{};
        st.linked = true;
        st.auth_status = "ENTER 2FA CODE";
        g.login_flow = true;
        g.login_password = true;
        g.login_email = "benni@example.com";
        return;
    }
    if (name == "chat-call" || name == "voice")
    {
        st.call_state = "connected";
        st.call_channel_name = "Lounge";
        st.call_guild = 101;
        st.call_channel = 2201;
        st.call_since = static_cast<unsigned long long>((g.unix_now == 0 ? 1765130400 : g.unix_now) - 1834);
        st.participants = {{11, "Mara", false, false, true, 100}, {12, "Alex", true, false, false, 100}, {1, "Benni", false, false, false, 100}};
        if (name == "voice")
            g.overlay = Overlay::Voice;
    }
    if (name == "actions")
    {
        g.sel_msg = "30005";
        g.action_msg = "30005";
        g.overlay = Overlay::Actions;
        g.action_index = 0;
        g.emoji_index = 1;
    }
    if (name == "keyboard")
    {
        g.reply_to = "30006";
        g.reply_name = "Mara";
        open_keyboard(KeyMode::Message);
        g.key_text = "Klar, bin um 20 Uhr da! Bring the boost pads";
        g.key_row = 2;
        g.key_col = 4;
        g.key_shift = false;
    }
    if (name == "friends")
    {
        g.guild.clear();
        g.rail_index = 0;
        g.channel.clear();
        g.home = HomeMode::Friends;
        g.zone = Zone::Main;
        g.friend_index = 1;
    }
    if (name == "dm")
    {
        g.guild.clear();
        g.rail_index = 0;
        g.channel = "4001";
        g.channel_dm = true;
        g.zone = Zone::Sidebar;
        g.side_index = 2;
        st.messages_channel = "4001";
        st.messages = {
            {"50001", "11", "Mara", "", "2025-12-07T17:40:00.000000+00:00", "Did you see the new season trailer?", false, false, false, false, false, "", "", {}, {}},
            {"50002", "1", "Benni", "", "2025-12-07T17:42:00.000000+00:00", "Yes!! The new map looks huge \xF0\x9F\x98\xAE", false, true, false, false, false, "", "", {}, {}},
            {"50003", "11", "Mara", "", "2025-12-07T17:43:00.000000+00:00", "We have to try it this weekend", false, false, false, false, false, "", "", {}, {{"\xF0\x9F\x91\x8D", 1, true}}},
        };
        st.typing.clear();
    }
    if (name == "settings")
    {
        g.overlay = Overlay::Settings;
        g.settings_index = 1;
    }
    if (name == "rail")
    {
        g.zone = Zone::Sidebar;
        g.side_index = 6;
    }
}
} // namespace yap::ui
