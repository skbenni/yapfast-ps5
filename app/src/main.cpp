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
constexpr Color kRail = color(18, 19, 25);
constexpr Color kSidebar = color(24, 26, 33);
constexpr Color kChat = color(30, 32, 39);
constexpr Color kBlue = color(88, 101, 242);

const char *kButtons[] = {"JOIN LAST", "JOIN BY ID", "LEAVE", "MUTE", "DEAFEN"};
const char *kRows[] = {"1234567890", "QWERTYUIOP", "ASDFGHJKL-", "ZXCVBNM._#"};
const char *kActions[] = {"SPACE", "BACK", "CLEAR", "CANCEL", "JOIN"};
const unsigned kActionWidths[] = {240, 240, 240, 240, 320};

enum class Screen
{
    Main,
    Keyboard
};

enum class Page
{
    Chat,
    Voice
};

yap::Client *g_client = nullptr;
yap::Pad g_pad;
Screen g_screen = Screen::Main;
Page g_page = Page::Chat;
int g_focus = 1;
int g_server_row = 0;
int g_channel_row = 0;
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

std::string uppercase(std::string value)
{
    for (char &character : value)
    {
        character = static_cast<char>(std::toupper(static_cast<unsigned char>(character)));
    }
    return value;
}

std::string guild_id(const yap::Snapshot &state)
{
    if (!g_fields[0].empty())
    {
        return g_fields[0];
    }
    return state.guild == 0 ? std::string{} : std::to_string(state.guild);
}

std::string active_channel_name(const yap::Snapshot &state)
{
    if (!state.channel_name.empty())
    {
        return uppercase(state.channel_name);
    }
    if (!g_fields[2].empty())
    {
        return uppercase(g_fields[2]);
    }
    return "VOICE CHANNEL";
}

void draw_header(Canvas &canvas, const yap::Snapshot &state)
{
    canvas.rectangle(420, 0, 1500, 128, kSidebar);
    canvas.text(430, 28, "YAPFAST", 6, kText);
    canvas.text(432, 82, g_page == Page::Chat ? "TEXT CHAT" : "VOICE CHANNEL", 3, kDim);

    const bool linked = state.linked;
    canvas.rectangle(1460, 35, 400, 58, linked ? color(20, 60, 45) : color(60, 30, 30));
    canvas.circle(1495, 64, 10, linked ? kAccent : kRed);
    canvas.text(1520, 52, linked ? "VOICE SERVICE ONLINE" : "VOICE SERVICE OFFLINE", 2,
                linked ? kAccent : kRed);
}

void draw_server_rail(Canvas &canvas, const yap::Snapshot &state)
{
    canvas.rectangle(0, 0, 90, 1080, kRail);
    canvas.circle(45, 46, 31, kBlue);
    canvas.text(37, 36, "Y", 4, kText);
    canvas.rectangle(24, 94, 42, 4, kPanelBright);

    const std::string current_guild = guild_id(state);
    const Color guild_fill = g_focus == 0 && g_server_row == 0 ? kAccent : kPanelBright;
    canvas.circle(45, 148, 30, guild_fill);
    if (current_guild.empty())
    {
        canvas.text(35, 139, "S", 3, g_focus == 0 && g_server_row == 0 ? kBackground : kText);
    }
    else
    {
        const std::string marker = current_guild.size() > 2
                                       ? current_guild.substr(current_guild.size() - 2)
                                       : current_guild;
        canvas.text(33, 139, marker, 2, g_focus == 0 && g_server_row == 0 ? kBackground : kText);
    }

    const Color add_fill = g_focus == 0 && g_server_row == 1 ? kAccent : kPanel;
    canvas.circle(45, 226, 29, add_fill);
    canvas.rectangle(31, 224, 28, 4, g_focus == 0 && g_server_row == 1 ? kBackground : kAccent);
    canvas.rectangle(43, 212, 4, 28, g_focus == 0 && g_server_row == 1 ? kBackground : kAccent);
}

void draw_call(Canvas &canvas, const yap::Snapshot &state)
{
    canvas.rectangle(430, 170, 1060, 550, kPanel);
    canvas.rectangle(430, 170, 8, 550, state.state == "connected" ? kAccent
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
    canvas.text(470, 215, status, 4, status_color);

    if (state.channel_name.empty())
    {
        canvas.text(470, 300, "NO CALL", 8, kDim);
        canvas.text(470, 420, "JOIN LAST OR OPEN SERVER SETUP", 3, kDim);
        canvas.text(470, 470, "OPTIONS LETS YOU ENTER GUILD AND CHANNEL IDS", 2, kDim);
    }
    else
    {
        const std::string channel = uppercase(state.channel_name);
        canvas.text(470, 300, channel.c_str(), 7, kText);
        char meta[96];
        std::snprintf(meta, sizeof meta, "GUILD %llu   CHANNEL %llu",
                      static_cast<unsigned long long>(state.guild),
                      static_cast<unsigned long long>(state.channel));
        canvas.text(472, 430, meta, 2, kDim);
    }

    canvas.text(470, 625, state.muted ? "MIC MUTED" : "MIC LIVE", 3, state.muted ? kRed : kAccent);
    canvas.text(700, 625, state.deafened ? "HEADPHONES OFF" : "HEADPHONES ON", 3,
                state.deafened ? kRed : kAccent);
    if (state.deafened)
    {
        canvas.text(1070, 625, "DEAFENED MUTES MIC", 2, kDim);
    }
}

void draw_people(Canvas &canvas, const yap::Snapshot &state)
{
    canvas.rectangle(1520, 170, 370, 550, kPanel);
    canvas.text(1550, 205, "VOICE", 3, kText);
    const char *voice_state = state.state == "connected" ? "CONNECTED"
                              : state.state == "connecting" ? "CONNECTING"
                                                             : "NOT IN CALL";
    canvas.text(1550, 244, voice_state, 2,
                state.state == "connected" ? kAccent : state.state == "connecting" ? kAmber : kDim);
    canvas.rectangle(1545, 280, 320, 3, kPanelBright);
    canvas.text(1550, 302, "IN THE CALL", 3, kText);
    if (state.state != "connected" || state.participants.empty())
    {
        canvas.text(1550, 352, "NO CALL MEMBERS", 2, kDim);
        return;
    }
    unsigned y = 352;
    int shown = 0;
    for (const yap::Participant &person : state.participants)
    {
        if (shown == 5)
        {
            break;
        }
        canvas.circle(1565, y + 16, person.speaking ? 12 : 8,
                      person.speaking ? kAccent : (person.muted ? kRed : kPanelBright));
        const std::string name = uppercase(person.name);
        canvas.text(1590, y, name.c_str(), 2, person.muted ? kDim : kText);
        if (person.muted)
        {
            canvas.text(1770, y, "MUTED", 2, kRed);
        }
        else if (person.speaking)
        {
            canvas.text(1770, y, "TALKING", 2, kAccent);
        }
        y += 62;
        ++shown;
    }
}

void draw_buttons(Canvas &canvas, const yap::Snapshot &state)
{
    const bool enabled[5] = {true, true, state.state != "idle", true, true};
    unsigned x = 430;
    for (int index = 0; index < 5; ++index)
    {
        const bool selected = index == g_selected;
        const bool on = (index == 3 && state.muted) || (index == 4 && state.deafened);
        Color fill = selected ? kAccent : kPanel;
        if (!enabled[index])
        {
            fill = color(24, 24, 30);
        }
        canvas.rectangle(x, 770, 200, 88, fill);
        if (selected)
        {
            canvas.rectangle(x, 770, 200, 5, kText);
        }
        Color label = selected ? kBackground : (enabled[index] ? kText : kDim);
        if (on && !selected)
        {
            label = kRed;
        }
        canvas.text(x + 18, 801, kButtons[index], 3, label);
        x += 216;
    }
}

void draw_footer(Canvas &canvas)
{
    canvas.rectangle(90, 930, 1830, 4, kPanelBright);
    canvas.text(430, 965, "LEFT RIGHT PANES   UP DOWN SELECT   CROSS OPEN   OPTIONS IDS", 2, kDim);
    canvas.text(430, 1002, "SQUARE MUTE   CIRCLE LEAVE   TRIANGLE JOIN   L1 R1 PAGE", 2, kDim);
    canvas.text(1650, 1010, "YAPFAST PS5", 2, kDim);
}

void draw_channel_sidebar(Canvas &canvas, const yap::Snapshot &state)
{
    canvas.rectangle(90, 0, 330, 1080, kSidebar);
    canvas.text(120, 32, "YAPFAST", 4, kText);
    canvas.text(120, 88, "SERVERS", 2, kDim);

    const std::string id = guild_id(state);
    const bool has_server = !id.empty();
    const bool server_selected = g_focus == 1 && g_server_row == 0;
    canvas.rectangle(106, 116, 294, 64, server_selected ? kPanelBright : kSidebar);
    canvas.circle(137, 148, 18, has_server ? kAccent : kDim);
    canvas.text(170, 132, has_server ? "SERVER" : "ADD SERVER", 2,
                server_selected ? kText : kDim);
    if (has_server)
    {
        const std::string suffix = id.size() > 6 ? id.substr(id.size() - 6) : id;
        canvas.text(170, 153, suffix, 2, kDim);
    }

    const bool add_selected = g_focus == 1 && g_server_row == 1;
    canvas.rectangle(106, 190, 294, 52, add_selected ? kPanelBright : kSidebar);
    canvas.rectangle(124, 210, 20, 4, add_selected ? kText : kAccent);
    canvas.rectangle(132, 202, 4, 20, add_selected ? kText : kAccent);
    canvas.text(170, 205, "ADD SERVER BY ID", 2, add_selected ? kText : kDim);

    canvas.rectangle(112, 265, 282, 3, kPanelBright);
    canvas.text(120, 290, "TEXT CHANNELS", 2, kDim);
    const bool chat_selected = g_focus == 1 && g_channel_row == 0;
    canvas.rectangle(106, 320, 294, 64, chat_selected ? kPanelBright : kSidebar);
    canvas.circle(137, 352, 4, chat_selected ? kAccent : kDim);
    canvas.text(160, 342, "CHAT", 3, chat_selected ? kText : kDim);
    canvas.text(160, 364, "NO TEXT SESSION", 2, kDim);

    canvas.text(120, 430, "VOICE CHANNELS", 2, kDim);
    const bool voice_selected = g_focus == 1 && g_channel_row == 1;
    canvas.rectangle(106, 460, 294, 64, voice_selected ? kPanelBright : kSidebar);
    canvas.circle(137, 492, 7, voice_selected ? kAccent : kDim);
    const std::string channel = active_channel_name(state);
    canvas.text(160, 477, channel.c_str(), 2, voice_selected ? kText : kDim);
    canvas.text(160, 499, state.linked ? "DAEMON READY" : "DAEMON OFFLINE", 2,
                state.linked ? kAccent : kDim);

    const bool channel_setup_selected = g_focus == 1 && g_channel_row == 2;
    canvas.rectangle(106, 540, 294, 52, channel_setup_selected ? kPanelBright : kSidebar);
    canvas.text(122, 558, "ADD CHANNEL BY ID", 2,
                channel_setup_selected ? kText : kDim);
}

void draw_chat_view(Canvas &canvas, const yap::Snapshot &state)
{
    canvas.rectangle(420, 128, 1080, 792, kChat);
    canvas.rectangle(420, 128, 1080, 72, kPanel);
    canvas.text(458, 150, "GENERAL CHAT", 4, kText);
    canvas.text(1240, 158, state.linked ? "VOICE LINKED" : "OFFLINE", 2,
                state.linked ? kAccent : kDim);

    canvas.rectangle(470, 300, 980, 350, kPanel);
    canvas.circle(960, 390, 30, kBlue);
    canvas.text(950, 380, "Y", 4, kText);
    canvas.text(650, 460, "TEXT CHAT IS NOT CONNECTED", 4, kText);
    canvas.text(610, 510, "THE DAEMON CURRENTLY PROVIDES VOICE STATE ONLY", 2, kDim);
    canvas.text(690, 555, "NO SERVER MESSAGES ARE AVAILABLE", 2, kDim);

    canvas.rectangle(450, 830, 1020, 62, kPanelBright);
    canvas.text(480, 851, "MESSAGE COMPOSER NEEDS A DISCORD TEXT BACKEND", 2, kDim);
}

void draw_notice(Canvas &canvas, const yap::Snapshot &state)
{
    const bool local = !g_notice.empty() && now_ms() < g_notice_until;
    const std::string &text = local ? g_notice : state.last_error;
    if (text.empty())
    {
        return;
    }
    const std::string display = uppercase(text);
    canvas.text(430, 1025, display.c_str(), 2, local ? kAmber : kRed);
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
    g_page = Page::Voice;
    g_focus = 2;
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
    if (edges.l1)
    {
        g_page = Page::Voice;
        g_focus = 1;
    }
    if (edges.r1)
    {
        g_page = Page::Chat;
        g_focus = 1;
    }
    if (edges.left)
    {
        g_focus = (g_focus + 3) % 4;
    }
    if (edges.right)
    {
        g_focus = (g_focus + 1) % 4;
    }
    if (edges.up || edges.down)
    {
        const int direction = edges.down ? 1 : -1;
        if (g_focus == 0)
        {
            g_server_row = (g_server_row + direction + 2) % 2;
        }
        else if (g_focus == 1)
        {
            g_channel_row = (g_channel_row + direction + 3) % 3;
        }
        else if (g_focus == 2 && g_page == Page::Voice)
        {
            g_selected = (g_selected + direction + 5) % 5;
        }
    }
    if (edges.cross)
    {
        if (g_focus == 0)
        {
            if (g_server_row == 1 || guild_id(state).empty())
            {
                g_screen = Screen::Keyboard;
                g_field = 0;
            }
            else
            {
                set_notice("SERVER SELECTED");
            }
        }
        else if (g_focus == 1)
        {
            if (g_channel_row == 0)
            {
                g_page = Page::Chat;
            }
            else if (g_channel_row == 1)
            {
                g_page = Page::Voice;
                client.join_last();
                set_notice("JOIN LAST REQUEST SENT");
            }
            else
            {
                g_screen = Screen::Keyboard;
                g_field = 0;
            }
        }
        else if (g_focus == 2)
        {
            if (g_page == Page::Voice)
            {
                activate(g_selected, client, state);
            }
            else
            {
                set_notice("TEXT CHAT BACKEND IS NOT CONNECTED");
            }
        }
        else if (g_focus == 3)
        {
            client.set_mute(!state.muted);
        }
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
        g_page = Page::Voice;
    }
    if (edges.options)
    {
        g_screen = Screen::Keyboard;
        g_field = 0;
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
    draw_server_rail(canvas, state);
    draw_channel_sidebar(canvas, state);
    draw_header(canvas, state);
    if (g_page == Page::Chat)
    {
        draw_chat_view(canvas, state);
    }
    else
    {
        draw_call(canvas, state);
    }
    draw_people(canvas, state);
    if (g_page == Page::Voice)
    {
        draw_buttons(canvas, state);
    }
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
