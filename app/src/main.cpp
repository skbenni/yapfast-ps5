#include "demo_renderer.hpp"

#include <cctype>
#include <chrono>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <string>

#include "yap_ipc.hpp"
#include "yap_pad.hpp"

extern "C" void yapfast_notify(const char *message) noexcept;

namespace
{
using ps5::demo::Canvas;
using ps5::demo::Color;

constexpr Color color(unsigned char r, unsigned char g, unsigned char b)
{
    return static_cast<Color>(0xff000000u | (static_cast<unsigned>(b) << 16) |
                              (static_cast<unsigned>(g) << 8) | r);
}

constexpr Color kBackground = color(16, 16, 20);
constexpr Color kPanel = color(30, 30, 38);
constexpr Color kPanelBright = color(44, 44, 56);
constexpr Color kText = color(236, 236, 241);
constexpr Color kDim = color(140, 140, 155);
constexpr Color kAccent = color(52, 211, 153);
constexpr Color kRed = color(239, 68, 68);
constexpr Color kAmber = color(245, 158, 11);

const char *kButtons[] = {"JOIN LAST", "JOIN BY ID", "LEAVE", "MUTE", "DEAFEN"};
const char *kRows[] = {"1234567890", "QWERTYUIOP", "ASDFGHJKL-", "ZXCVBNM._#"};
const char *kActions[] = {"SPACE", "BACK", "CLEAR", "CANCEL", "JOIN"};
const unsigned kActionWidths[] = {240, 240, 240, 240, 320};

enum class Screen
{
    Main,
    Keyboard
};

yap::Client *g_client = nullptr;
yap::Pad g_pad;
Screen g_screen = Screen::Main;
int g_selected = 0;
int g_field = 0;
int g_row = 0;
int g_col = 0;
std::string g_fields[3];
std::string g_notice;
unsigned long long g_notice_until = 0;

unsigned long long now_ms()
{
    using namespace std::chrono;
    return duration_cast<milliseconds>(steady_clock::now().time_since_epoch()).count();
}

void set_notice(const char *text)
{
    g_notice = text;
    g_notice_until = now_ms() + 3000;
}

void draw_header(Canvas &canvas, const yap::Snapshot &state)
{
    canvas.text(100, 72, "YAPFAST", 10, kText);
    canvas.text(104, 178, "VOICE, FROM THE BACKGROUND", 3, kDim);

    const bool linked = state.linked;
    canvas.rectangle(1380, 84, 440, 64, linked ? color(20, 60, 45) : color(60, 30, 30));
    canvas.circle(1420, 116, 12, linked ? kAccent : kRed);
    canvas.text(1450, 96, linked ? "DAEMON LINKED" : "DAEMON OFFLINE", 3, linked ? kAccent : kRed);

    if (!linked)
    {
        canvas.text(1380, 168, "STARTING PAYLOAD...", 2, kDim);
    }
    else
    {
        canvas.text(1380, 168, "CALLS KEEP RUNNING", 2, kDim);
    }
}

void draw_call(Canvas &canvas, const yap::Snapshot &state)
{
    canvas.rectangle(100, 260, 1080, 430, kPanel);
    canvas.rectangle(100, 260, 8, 430, state.state == "connected" ? kAccent
                                        : state.state == "connecting" ? kAmber
                                                                      : kDim);

    const char *status = "IDLE";
    Color status_color = kDim;
    if (state.state == "connected")
    {
        status = "IN CALL";
        status_color = kAccent;
    }
    else if (state.state == "connecting")
    {
        status = "CONNECTING";
        status_color = kAmber;
    }
    canvas.text(140, 300, status, 4, status_color);

    if (state.channel_name.empty())
    {
        canvas.text(140, 370, "NO CALL", 8, kDim);
        canvas.text(140, 470, "JOIN LAST, OR PRESS OPTIONS", 3, kDim);
        canvas.text(140, 510, "AND TYPE GUILD + CHANNEL IDS.", 3, kDim);
    }
    else
    {
        canvas.text(140, 370, state.channel_name.c_str(), 8, kText);
        char meta[96];
        std::snprintf(meta, sizeof meta, "GUILD %llu   CHANNEL %llu",
                      static_cast<unsigned long long>(state.guild),
                      static_cast<unsigned long long>(state.channel));
        canvas.text(142, 490, meta, 2, kDim);
    }

    canvas.text(140, 590, state.muted ? "MIC MUTED" : "MIC LIVE", 3, state.muted ? kRed : kAccent);
    canvas.text(360, 590, state.deafened ? "HEADPHONES OFF" : "HEADPHONES ON", 3,
                state.deafened ? kRed : kAccent);
    if (state.deafened)
    {
        canvas.text(700, 590, "DEAFENED MUTES THE MIC TOO", 2, kDim);
    }
}

void draw_people(Canvas &canvas, const yap::Snapshot &state)
{
    canvas.rectangle(1220, 260, 600, 430, kPanel);
    canvas.text(1260, 300, "IN THE CALL", 4, kText);
    if (state.state != "connected" || state.participants.empty())
    {
        canvas.text(1260, 380, "NOBODY YET", 3, kDim);
        return;
    }
    unsigned y = 380;
    int shown = 0;
    for (const yap::Participant &person : state.participants)
    {
        if (shown == 5)
        {
            break;
        }
        canvas.circle(1280, y + 16, person.speaking ? 12 : 8,
                      person.speaking ? kAccent : (person.muted ? kRed : kPanelBright));
        canvas.text(1310, y, person.name.c_str(), 3, person.muted ? kDim : kText);
        if (person.muted)
        {
            canvas.text(1700, y, "MUTED", 2, kRed);
        }
        else if (person.speaking)
        {
            canvas.text(1700, y, "TALKING", 2, kAccent);
        }
        y += 62;
        ++shown;
    }
}

void draw_buttons(Canvas &canvas, const yap::Snapshot &state)
{
    const bool enabled[5] = {true, true, state.state != "idle", true, true};
    unsigned x = 100;
    for (int index = 0; index < 5; ++index)
    {
        const bool selected = index == g_selected;
        const bool on = (index == 3 && state.muted) || (index == 4 && state.deafened);
        Color fill = selected ? kAccent : kPanel;
        if (!enabled[index])
        {
            fill = color(24, 24, 30);
        }
        canvas.rectangle(x, 760, 320, 100, fill);
        if (selected)
        {
            canvas.rectangle(x, 760, 320, 6, kText);
        }
        Color label = selected ? kBackground : (enabled[index] ? kText : kDim);
        if (on && !selected)
        {
            label = kRed;
        }
        canvas.text(x + 26, 792, kButtons[index], 4, label);
        x += 350;
    }
}

void draw_footer(Canvas &canvas)
{
    canvas.rectangle(100, 930, 1720, 4, kPanelBright);
    canvas.text(100, 965, "STICK MOVE   CROSS OK   SQUARE MUTE   CIRCLE LEAVE   TRIANGLE JOIN   OPTIONS IDS",
                3, kDim);
    canvas.text(1580, 1010, "YAPFAST PS5", 2, kDim);
}

void draw_notice(Canvas &canvas, const yap::Snapshot &state)
{
    const bool local = !g_notice.empty() && now_ms() < g_notice_until;
    const std::string &text = local ? g_notice : state.last_error;
    if (text.empty())
    {
        return;
    }
    canvas.text(100, 1015, text.c_str(), 3, local ? kAmber : kRed);
}

void type_char(char value)
{
    std::string &field = g_fields[g_field];
    if (g_field < 2)
    {
        if (std::isdigit(static_cast<unsigned char>(value)) == 0)
        {
            return;
        }
    }
    else
    {
        const bool allowed = std::isalnum(static_cast<unsigned char>(value)) != 0 ||
                             std::strchr(" ._-/", value) != nullptr;
        if (!allowed || field.size() >= 32)
        {
            return;
        }
    }
    if (field.size() < 32)
    {
        field.push_back(value);
    }
}

void pop_char()
{
    if (!g_fields[g_field].empty())
    {
        g_fields[g_field].pop_back();
    }
}

void join_typed(yap::Client &client)
{
    const unsigned long long guild = std::strtoull(g_fields[0].c_str(), nullptr, 10);
    const unsigned long long channel = std::strtoull(g_fields[1].c_str(), nullptr, 10);
    if (guild == 0 || channel == 0)
    {
        set_notice("ENTER A GUILD AND A CHANNEL ID");
        return;
    }
    client.join(guild, channel, g_fields[2].empty() ? "VOICE" : g_fields[2]);
    set_notice("JOIN REQUEST SENT TO THE PAYLOAD");
    g_screen = Screen::Main;
    g_selected = 0;
}

void draw_keyboard(Canvas &canvas)
{
    canvas.clear(kBackground);
    canvas.rectangle(100, 220, 1720, 760, kPanel);
    canvas.text(140, 246, "JOIN BY ID", 4, kText);
    canvas.text(140, 300, "TYPE WITH THE STICK AND CROSS", 2, kDim);

    const char *labels[3] = {"GUILD ID", "CHANNEL ID", "NAME (OPTIONAL)"};
    for (int index = 0; index < 3; ++index)
    {
        const unsigned y = 330 + static_cast<unsigned>(index) * 64;
        const bool selected = index == g_field;
        canvas.rectangle(140, y, 1640, 54, selected ? kAccent : kPanelBright);
        canvas.rectangle(144, y + 4, 1632, 46, color(20, 20, 26));
        canvas.text(160, y + 12, labels[index], 3, selected ? kAccent : kDim);
        std::string value = g_fields[index];
        if (selected)
        {
            value.push_back('_');
        }
        canvas.text(560, y + 8, value.c_str(), 4, kText);
    }

    for (int row = 0; row < 4; ++row)
    {
        const unsigned y = 548 + static_cast<unsigned>(row) * 86;
        for (int col = 0; col < 10; ++col)
        {
            const unsigned x = 156 + static_cast<unsigned>(col) * 162;
            const bool selected = g_row == row && g_col == col;
            canvas.rectangle(x, y, 150, 74, selected ? kAccent : kPanelBright);
            const char glyph[2] = {kRows[row][col], '\0'};
            canvas.text(x + 58, y + 20, glyph, 5, selected ? kBackground : kText);
        }
    }

    unsigned x = 280;
    for (int index = 0; index < 5; ++index)
    {
        const bool selected = g_row == 4 && g_col == index;
        const unsigned width = kActionWidths[index];
        canvas.rectangle(x, 900, width, 52, selected ? kAccent : kPanelBright);
        canvas.text(x + 24, 912, kActions[index], 3, selected ? kBackground : kText);
        x += width + 20;
    }

    canvas.text(140, 966, "L1/R1 FIELD   STICK MOVE   CROSS TYPE   SQUARE BACK   OPTIONS JOIN   CIRCLE CLOSE",
                2, kDim);
}

void activate(int index, yap::Client &client, const yap::Snapshot &state)
{
    switch (index)
    {
    case 0:
        client.join_last();
        break;
    case 1:
        g_screen = Screen::Keyboard;
        g_row = 0;
        g_col = 0;
        break;
    case 2:
        client.leave();
        break;
    case 3:
        client.set_mute(!state.muted);
        break;
    case 4:
        client.set_deafen(!state.deafened);
        break;
    default:
        break;
    }
}

void handle_main(const yap::PadState &edges, yap::Client &client, const yap::Snapshot &state)
{
    if (edges.left || edges.up || edges.l1)
    {
        g_selected = (g_selected + 4) % 5;
    }
    if (edges.right || edges.down || edges.r1)
    {
        g_selected = (g_selected + 1) % 5;
    }
    if (edges.cross)
    {
        activate(g_selected, client, state);
    }
    if (edges.square)
    {
        client.set_mute(!state.muted);
    }
    if (edges.circle)
    {
        client.leave();
    }
    if (edges.triangle)
    {
        client.join_last();
    }
    if (edges.options)
    {
        g_screen = Screen::Keyboard;
        g_row = 0;
        g_col = 0;
    }
}

void handle_keyboard(const yap::PadState &edges, yap::Client &client)
{
    if (edges.l1)
    {
        g_field = (g_field + 2) % 3;
    }
    if (edges.r1)
    {
        g_field = (g_field + 1) % 3;
    }
    if (edges.up && g_row > 0)
    {
        --g_row;
    }
    if (edges.down && g_row < 4)
    {
        ++g_row;
        if (g_row == 4 && g_col > 4)
        {
            g_col = 4;
        }
    }
    if (edges.left)
    {
        g_col = g_row < 4 ? (g_col + 9) % 10 : (g_col + 4) % 5;
    }
    if (edges.right)
    {
        g_col = g_row < 4 ? (g_col + 1) % 10 : (g_col + 1) % 5;
    }
    if (edges.square)
    {
        pop_char();
    }
    if (edges.circle)
    {
        g_screen = Screen::Main;
    }
    if (edges.options)
    {
        join_typed(client);
    }
    if (!edges.cross)
    {
        return;
    }
    if (g_row < 4)
    {
        type_char(kRows[g_row][g_col]);
        return;
    }
    switch (g_col)
    {
    case 0:
        if (g_field == 2)
        {
            type_char(' ');
        }
        break;
    case 1:
        pop_char();
        break;
    case 2:
        g_fields[g_field].clear();
        break;
    case 3:
        g_screen = Screen::Main;
        break;
    case 4:
        join_typed(client);
        break;
    default:
        break;
    }
}

void draw_scene(Canvas &canvas) noexcept
{
    if (g_client == nullptr)
    {
        return;
    }
    g_client->poll();
    const yap::Snapshot state = g_client->snapshot();
    const yap::PadState edges = g_pad.poll();

    if (g_screen == Screen::Keyboard)
    {
        handle_keyboard(edges, *g_client);
        draw_keyboard(canvas);
        return;
    }

    handle_main(edges, *g_client, state);

    canvas.clear(kBackground);
    draw_header(canvas, state);
    draw_call(canvas, state);
    draw_people(canvas, state);
    draw_buttons(canvas, state);
    draw_footer(canvas);
    draw_notice(canvas, state);
}
} // namespace

int main()
{
    yapfast_notify("Yapfast app entered main");
    g_pad.open();
    static yap::Client client;
    g_client = &client;
    client.poll();
    ps5::demo::run(draw_scene, "YAPFAST PS5 READY");
}
