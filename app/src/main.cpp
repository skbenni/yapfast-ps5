#include "demo_renderer.hpp"

#include <algorithm>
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
const unsigned kActionWidths[] = {240, 240, 240, 240, 320};

enum class Screen
{
    Main,
    Keyboard
};

enum class Page
{
    Chat,
    Voice,
    Link
};

enum class LoginView
{
    Choose,
    Qr
};

enum class KeyboardMode
{
    VoiceIds,
    Message,
    Token
};

yap::Client *g_client = nullptr;
yap::Pad g_pad;
Screen g_screen = Screen::Main;
Page g_page = Page::Link;
LoginView g_login_view = LoginView::Choose;
KeyboardMode g_keyboard_mode = KeyboardMode::VoiceIds;
int g_focus = 1;
int g_server_row = 0;
int g_channel_row = 0;
std::string g_selected_server;
std::string g_selected_text_channel;
std::string g_chat_draft;
std::string g_discord_token;
bool g_token_lowercase = true;
int g_login_choice = 0;
bool g_local_preview = false;
unsigned long long g_last_history_request = 0;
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

void show_login_options()
{
    g_page = Page::Link;
    g_login_view = LoginView::Choose;
    g_login_choice = 0;
    g_local_preview = false;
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

const yap::Guild *selected_server(const yap::Snapshot &state)
{
    for (const yap::Guild &guild : state.guilds)
    {
        if (guild.id == g_selected_server)
        {
            return &guild;
        }
    }
    return nullptr;
}

const yap::Channel *selected_channel(const yap::Snapshot &state)
{
    for (const yap::Channel &channel : state.channels)
    {
        if (channel.id == g_selected_text_channel)
        {
            return &channel;
        }
    }
    return nullptr;
}

void draw_header(Canvas &canvas, const yap::Snapshot &state)
{
    canvas.rectangle(420, 0, 1500, 128, kSidebar);
    canvas.text(430, 28, "YAPFAST", 6, kText);
    const char *page = g_page == Page::Chat ? "DISCORD CHAT"
                       : g_page == Page::Voice ? "VOICE CHANNEL"
                                               : "SIGN IN TO YAPFAST";
    canvas.text(432, 82, page, 3, kDim);

    const bool linked = state.discord_linked || state.linked;
    const char *status = state.discord_linked ? "DISCORD LINKED"
                         : state.linked ? "VOICE SERVICE ONLINE"
                                        : "DISCORD NOT LINKED";
    canvas.rectangle(1460, 35, 400, 58, linked ? color(20, 60, 45) : color(60, 30, 30));
    canvas.circle(1495, 64, 10, linked ? kAccent : kRed);
    canvas.text(1520, 52, status, 2, linked ? kAccent : kRed);
}

void draw_server_rail(Canvas &canvas, const yap::Snapshot &state)
{
    canvas.rectangle(0, 0, 90, 1080, kRail);
    canvas.circle(45, 46, 31, kBlue);
    canvas.text(37, 36, "Y", 4, kText);
    canvas.rectangle(24, 94, 42, 4, kPanelBright);

    const std::size_t count = std::min<std::size_t>(state.guilds.size(), 9);
    for (std::size_t index = 0; index < count; ++index)
    {
        const unsigned y = 144 + static_cast<unsigned>(index) * 72;
        const bool selected = g_focus == 0 && g_server_row == static_cast<int>(index);
        canvas.circle(45, y, 29, selected ? kAccent : kPanelBright);
        const std::string initial = state.guilds[index].name.empty()
                                        ? "S"
                                        : uppercase(state.guilds[index].name.substr(0, 1));
        canvas.text(36, y - 9, initial.c_str(), 3, selected ? kBackground : kText);
    }

    const unsigned add_y = 144 + static_cast<unsigned>(count) * 72;
    const bool add_selected = g_focus == 0 && g_server_row == static_cast<int>(count);
    canvas.circle(45, add_y, 29, add_selected ? kAccent : kPanel);
    canvas.rectangle(31, add_y - 2, 28, 4, add_selected ? kBackground : kAccent);
    canvas.rectangle(43, add_y - 14, 4, 28, add_selected ? kBackground : kAccent);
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
    if (g_page == Page::Link)
    {
        canvas.text(1650, 1010, "YAPFAST PS5", 2, kDim);
        return;
    }
    canvas.text(430, 965, "LEFT RIGHT PANES   UP DOWN SELECT   CROSS OPEN   OPTIONS IDS", 2, kDim);
    canvas.text(430, 1002, "SQUARE MUTE   CIRCLE LEAVE   TRIANGLE JOIN   L1 R1 PAGE", 2, kDim);
    canvas.text(1650, 1010, "YAPFAST PS5", 2, kDim);
}

void draw_channel_sidebar(Canvas &canvas, const yap::Snapshot &state)
{
    canvas.rectangle(90, 0, 330, 1080, kSidebar);
    canvas.text(120, 32, "YAPFAST", 4, kText);
    canvas.text(120, 88, "SERVERS", 2, kDim);

    const yap::Guild *server = selected_server(state);
    if (server == nullptr && !state.guilds.empty())
    {
        server = &state.guilds.front();
    }
    const std::string server_name = g_local_preview ? "LOCAL PREVIEW"
                                      : server == nullptr ? "NO DISCORD SERVER"
                                                          : uppercase(server->name);
    canvas.text(120, 116, server_name.c_str(), 2, kText);

    const bool link_selected = g_focus == 1 && !state.discord_linked;
    canvas.rectangle(106, 148, 294, 52, link_selected ? kPanelBright : kSidebar);
    canvas.rectangle(124, 170, 20, 4, link_selected ? kText : kAccent);
    canvas.rectangle(132, 162, 4, 20, link_selected ? kText : kAccent);
    canvas.text(160, 163, state.discord_linked ? "DISCORD LINKED"
                          : g_local_preview ? "LOCAL PREVIEW"
                                            : "DISCORD LOGIN", 2,
                link_selected ? kText : kDim);

    canvas.rectangle(112, 218, 282, 3, kPanelBright);
    canvas.text(120, 238, "CHANNELS", 2, kDim);

    const std::size_t count = std::min<std::size_t>(state.channels.size(), 12);
    for (std::size_t index = 0; index < count; ++index)
    {
        const unsigned y = 270 + static_cast<unsigned>(index) * 48;
        const bool selected = g_focus == 1 && g_channel_row == static_cast<int>(index);
        canvas.rectangle(106, y, 294, 44, selected ? kPanelBright : kSidebar);
        if (state.channels[index].voice)
        {
            canvas.circle(130, y + 22, 6, selected ? kAccent : kDim);
        }
        else
        {
            canvas.rectangle(124, y + 18, 12, 3, selected ? kAccent : kDim);
        }
        const std::string name = uppercase(state.channels[index].name);
        canvas.text(152, y + 14, name.c_str(), 2, selected ? kText : kDim);
    }

    const int add_row = static_cast<int>(count);
    const bool add_selected = g_focus == 1 && g_channel_row == add_row;
    const unsigned add_y = 270 + static_cast<unsigned>(count) * 48;
    canvas.rectangle(106, add_y, 294, 44, add_selected ? kPanelBright : kSidebar);
    canvas.text(124, add_y + 14, state.discord_linked ? "ADD BY ID" : "LINK DISCORD", 2,
                add_selected ? kText : kDim);
}

void draw_chat_view(Canvas &canvas, const yap::Snapshot &state)
{
    canvas.rectangle(420, 128, 1080, 792, kChat);
    canvas.rectangle(420, 128, 1080, 72, kPanel);
    const yap::Channel *channel = selected_channel(state);
    const std::string title = g_local_preview ? "# GENERAL - LOCAL PREVIEW"
                             : channel == nullptr ? "SELECT A TEXT CHANNEL"
                                                  : uppercase(channel->name);
    canvas.text(458, 150, title.c_str(), 3, kText);
    if (!state.discord_linked && g_local_preview)
    {
        canvas.rectangle(470, 300, 980, 430, kPanel);
        canvas.text(520, 334, "SAMPLE CONVERSATION", 3, kAccent);
        canvas.circle(532, 414, 10, kBlue);
        canvas.text(558, 402, "MARA", 2, kAccent);
        canvas.text(558, 428, "Hey, are we still playing tonight?", 2, kText);
        canvas.circle(532, 504, 10, kAccent);
        canvas.text(558, 492, "ALEX", 2, kAccent);
        canvas.text(558, 518, "Yes, meet in the voice channel at eight.", 2, kText);
        canvas.circle(532, 594, 10, kBlue);
        canvas.text(558, 582, "MARA", 2, kAccent);
        canvas.text(558, 608, "Perfect. See you there!", 2, kText);
    }
    else if (!state.discord_linked)
    {
        canvas.rectangle(470, 300, 980, 350, kPanel);
        canvas.circle(960, 390, 30, kBlue);
        canvas.text(950, 380, "Y", 4, kText);
        canvas.text(690, 460, "LINK DISCORD TO LOAD SERVERS", 3, kText);
        canvas.text(640, 510, "SELECT DISCORD LOGIN TO CHOOSE TOKEN OR QR", 2, kDim);
    }
    else if (g_selected_text_channel.empty())
    {
        canvas.text(720, 480, "SELECT A CHANNEL", 4, kDim);
    }
    else if (state.messages.empty())
    {
        canvas.text(740, 480, "NO MESSAGES YET", 4, kDim);
    }
    else
    {
        unsigned y = 220;
        const std::size_t first = state.messages.size() > 8 ? state.messages.size() - 8 : 0;
        for (std::size_t index = first; index < state.messages.size(); ++index)
        {
            const yap::ChatMessage &message = state.messages[index];
            canvas.circle(474, y + 12, 10, index % 2 == 0 ? kBlue : kAccent);
            const std::string author = uppercase(message.author);
            canvas.text(500, y, author.c_str(), 2, kAccent);
            std::string content = uppercase(message.content);
            if (content.size() > 74)
            {
                content.resize(74);
            }
            canvas.text(500, y + 24, content.c_str(), 2, kText);
            y += 72;
        }
    }
    canvas.rectangle(450, 830, 1020, 62, kPanelBright);
    const std::string composer = state.discord_linked && !g_selected_text_channel.empty()
                                     ? (g_chat_draft.empty() ? "OPTIONS TO WRITE A MESSAGE"
                                                             : uppercase(g_chat_draft))
                                     : "LINK DISCORD AND SELECT A TEXT CHANNEL";
    canvas.text(480, 851, composer.c_str(), 2, kDim);
}

void draw_link_view(Canvas &canvas, const yap::Snapshot &state)
{
    if (g_login_view == LoginView::Choose)
    {
        canvas.rectangle(460, 190, 1000, 620, kPanel);
        canvas.text(500, 226, "SIGN IN TO YAPFAST", 4, kText);
        canvas.text(500, 280, "LINK YOUR DISCORD ACCOUNT WITH YOUR PHONE", 2, kDim);

        canvas.rectangle(500, 326, 500, 132, color(56, 29, 34));
        canvas.circle(526, 358, 10, kRed);
        canvas.text(522, 349, "!", 2, kText);
        canvas.text(550, 344, "DISCORD DOESN'T ALLOW APPS LIKE YAPFAST", 2, kText);
        canvas.text(520, 380, "ON PERSONAL ACCOUNTS. LINKING CAN PUT", 2, kText);
        canvas.text(520, 410, "YOUR ACCOUNT AT RISK OF SUSPENSION.", 2, kText);

        const bool qr_selected = g_login_choice == 0;
        canvas.rectangle(500, 482, 238, 66, qr_selected ? kBlue : kPanelBright);
        canvas.text(522, 504, "SHOW THE CODE", 3, qr_selected ? kText : kDim);
        const bool token_selected = g_login_choice == 1;
        canvas.rectangle(750, 482, 250, 66, token_selected ? kBlue : kPanelBright);
        canvas.text(778, 504, "USE A TOKEN", 3, token_selected ? kText : kDim);
        canvas.text(500, 572, "A TOKEN MAY SIGN THE OTHER APP OR BROWSER OUT.", 2, kDim);
        canvas.text(500, 604, "THE QR CODE IS THE SAFER WAY TO LINK.", 2, kDim);

        canvas.rectangle(1030, 230, 3, 520, kPanelBright);
        const bool preview_selected = g_login_choice == 2;
        canvas.circle(1230, 316, 40, kPanelBright);
        canvas.circle(1230, 316, 22, kBlue);
        canvas.text(1221, 306, "Y", 4, kText);
        canvas.text(1150, 382, "JUST LOOKING?", 3, kText);
        canvas.text(1100, 428, "Browse sample conversations.", 2, kDim);
        canvas.text(1110, 456, "Nothing is sent to Discord.", 2, kDim);
        canvas.rectangle(1080, 510, 300, 62, preview_selected ? kBlue : kPanelBright);
        canvas.text(1100, 531, "EXPLORE LOCAL PREVIEW", 2,
                    preview_selected ? kText : kDim);
        canvas.text(500, 686, "UP/DOWN SELECT   CROSS CONTINUE   CIRCLE BACK", 2, kDim);
        if (!state.auth_status.empty())
        {
            const std::string status = uppercase(state.auth_status);
            canvas.text(500, 738, status.c_str(), 2, kAccent);
        }
        return;
    }

    canvas.rectangle(420, 128, 1080, 792, kChat);
    const bool token_page = state.auth_status == "OPEN TOKEN PAGE IN BROWSER";
    const bool captcha = state.auth_status == "SOLVE CAPTCHA ON PHONE" ||
                         state.auth_status == "CHECKING CAPTCHA";
    canvas.text(470, 170, token_page ? "TOKEN LOGIN" : captcha ? "DISCORD CAPTCHA" : "LINK DISCORD BY QR",
                5, kText);
    if (state.qr_width == 0 || state.qr_bits.size() < state.qr_width * state.qr_width)
    {
        canvas.text(500, 300, state.auth_status.empty() ? "PREPARING LOGIN" : uppercase(state.auth_status),
                    3, kAmber);
        const bool waiting = token_page || state.auth_status == "CHECKING TOKEN" ||
                             state.auth_status == "CHECKING CAPTCHA" ||
                             state.auth_status == "CONNECTING" ||
                             state.auth_status == "CANCELLING";
        const char *hint = token_page ? "WAITING FOR TOKEN PAGE" :
                           waiting ? "WAITING FOR DISCORD" :
                                     "USE YOUR DISCORD MOBILE APP TO SCAN THE QR";
        canvas.text(500, 360, hint, 2, kDim);
        return;
    }

    const unsigned module = std::max(4u, std::min(12u, 430u / (state.qr_width + 8)));
    const unsigned quiet = 4 * module;
    const unsigned side = state.qr_width * module + quiet * 2;
    const unsigned origin_x = 960 - side / 2;
    const unsigned origin_y = 230;
    canvas.rectangle(origin_x, origin_y, side, side, kText);
    for (unsigned row = 0; row < state.qr_width; ++row)
    {
        for (unsigned column = 0; column < state.qr_width; ++column)
        {
            if (state.qr_bits[row * state.qr_width + column] == '1')
            {
                canvas.rectangle(origin_x + quiet + column * module,
                                 origin_y + quiet + row * module, module, module, kBackground);
            }
        }
    }
    const unsigned info_y = origin_y + side + 24;
    canvas.text(650, info_y,
                state.auth_status.empty() ? "SCAN WITH DISCORD MOBILE" : uppercase(state.auth_status),
                3, kAccent);
    unsigned cancel_y = info_y + 78;
    if (!state.auth_url.empty())
    {
        const std::size_t split = 80;
        const std::string first = state.auth_url.substr(0, split);
        const std::string second = state.auth_url.size() > split ? state.auth_url.substr(split) : "";
        canvas.text(500, info_y + 34, first.c_str(), 1, kDim);
        if (!second.empty())
        {
            canvas.text(500, info_y + 54, second.c_str(), 1, kDim);
            cancel_y += 20;
        }
    }
    canvas.text(740, cancel_y, "CIRCLE CANCELS", 2, kDim);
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
    if (g_keyboard_mode == KeyboardMode::Token)
    {
        const bool allowed = std::isalnum(static_cast<unsigned char>(value)) != 0 ||
                             std::strchr("._-", value) != nullptr;
        if (allowed && g_discord_token.size() < 4096)
        {
            g_discord_token.push_back(value);
        }
        return;
    }
    if (g_keyboard_mode == KeyboardMode::Message)
    {
        const bool allowed = std::isalnum(static_cast<unsigned char>(value)) != 0 ||
                             std::strchr(" .,!?'_-@#:/", value) != nullptr;
        if (allowed && g_chat_draft.size() < 1800)
        {
            g_chat_draft.push_back(value);
        }
        return;
    }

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
    if (g_keyboard_mode == KeyboardMode::Token)
    {
        if (!g_discord_token.empty())
        {
            g_discord_token.back() = '\0';
            g_discord_token.pop_back();
        }
        return;
    }
    if (g_keyboard_mode == KeyboardMode::Message)
    {
        if (!g_chat_draft.empty())
        {
            g_chat_draft.pop_back();
        }
        return;
    }
    if (!g_fields[g_field].empty())
    {
        g_fields[g_field].pop_back();
    }
}

void clear_discord_token()
{
    std::fill(g_discord_token.begin(), g_discord_token.end(), '\0');
    g_discord_token.clear();
}

void submit_discord_token(yap::Client &client)
{
    if (g_discord_token.empty())
    {
        set_notice("ENTER A DISCORD TOKEN");
        return;
    }
    client.link_discord_token(g_discord_token);
    clear_discord_token();
    g_keyboard_mode = KeyboardMode::VoiceIds;
    g_screen = Screen::Main;
    g_page = Page::Link;
    g_login_view = LoginView::Choose;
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
    g_keyboard_mode = KeyboardMode::VoiceIds;
    g_page = Page::Voice;
    g_focus = 2;
    g_selected = 0;
}

void send_typed_message(yap::Client &client)
{
    if (g_selected_text_channel.empty() || g_chat_draft.empty())
    {
        set_notice("SELECT A TEXT CHANNEL AND WRITE A MESSAGE");
        return;
    }
    client.send_message(g_selected_text_channel, g_chat_draft);
    g_chat_draft.clear();
    g_keyboard_mode = KeyboardMode::VoiceIds;
    g_screen = Screen::Main;
    g_page = Page::Chat;
    set_notice("SENDING MESSAGE TO DISCORD");
}

void draw_keyboard(Canvas &canvas)
{
    const bool message = g_keyboard_mode == KeyboardMode::Message;
    const bool token = g_keyboard_mode == KeyboardMode::Token;
    const char *actions[5] = {
        message ? "SPACE" : token ? (g_token_lowercase ? "UPPER" : "LOWER") : "SPACE",
        "BACK", "CLEAR", "CANCEL", message ? "SEND" : token ? "LINK" : "JOIN"};
    canvas.clear(kBackground);
    canvas.rectangle(100, 220, 1720, 760, kPanel);
    canvas.text(140, 246, message ? "WRITE MESSAGE" : token ? "DISCORD TOKEN" : "JOIN BY ID", 4,
                kText);
    canvas.text(140, 300, "TYPE WITH THE D PAD AND CROSS", 2, kDim);

    if (message || token)
    {
        canvas.rectangle(140, 340, 1640, 82, token ? kBlue : kAccent);
        canvas.rectangle(144, 344, 1632, 74, color(20, 20, 26));
        std::string value;
        if (token)
        {
            const std::size_t visible = std::min<std::size_t>(g_discord_token.size(), 96);
            value.assign(visible, '*');
            value += "  ";
            value += std::to_string(g_discord_token.size());
            value += " CHARS";
        }
        else
        {
            value = g_chat_draft;
        }
        if (value.size() > 96)
        {
            value = value.substr(value.size() - 96);
        }
        if (!token)
        {
            value.push_back('_');
        }
        canvas.text(160, 366, value.c_str(), 3, kText);
    }
    else
    {
        const char *labels[3] = {"GUILD ID", "CHANNEL ID", "NAME OPTIONAL"};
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
    }

    for (int row = 0; row < 4; ++row)
    {
        const unsigned y = 548 + static_cast<unsigned>(row) * 86;
        for (int col = 0; col < 10; ++col)
        {
            const unsigned x = 156 + static_cast<unsigned>(col) * 162;
            const bool selected = g_row == row && g_col == col;
            canvas.rectangle(x, y, 150, 74, selected ? kAccent : kPanelBright);
            char value = kRows[row][col];
            if (token && std::isalpha(static_cast<unsigned char>(value)) != 0)
            {
                value = static_cast<char>(g_token_lowercase
                                              ? std::tolower(static_cast<unsigned char>(value))
                                              : std::toupper(static_cast<unsigned char>(value)));
            }
            const char glyph[2] = {value, '\0'};
            canvas.text(x + 58, y + 20, glyph, 5, selected ? kBackground : kText);
        }
    }

    unsigned x = 280;
    for (int index = 0; index < 5; ++index)
    {
        const bool selected = g_row == 4 && g_col == index;
        const unsigned width = kActionWidths[index];
        canvas.rectangle(x, 900, width, 52, selected ? kAccent : kPanelBright);
        canvas.text(x + 24, 912, actions[index], 3, selected ? kBackground : kText);
        x += width + 20;
    }

    canvas.text(140, 966,
                message ? "CROSS TYPE   SQUARE BACK   OPTIONS SEND   CIRCLE CANCEL"
                : token ? "CROSS TYPE   SQUARE BACK   OPTIONS LINK   CIRCLE CANCEL"
                        : "L1/R1 FIELD   CROSS TYPE   SQUARE BACK   OPTIONS JOIN   CIRCLE CLOSE",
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
        g_keyboard_mode = KeyboardMode::VoiceIds;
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
    if (g_page == Page::Link)
    {
        if (g_login_view == LoginView::Choose)
        {
            if (edges.up || edges.down)
            {
                g_login_choice = (g_login_choice + (edges.down ? 1 : 2)) % 3;
            }
            if (edges.cross && g_login_choice == 0)
            {
                g_login_view = LoginView::Qr;
                client.link_discord();
            }
            else if (edges.cross && g_login_choice == 1)
            {
                g_login_view = LoginView::Qr;
                client.link_discord_token_page();
            }
            else if (edges.cross)
            {
                g_local_preview = true;
                g_page = Page::Chat;
                g_focus = 2;
            }
            if (edges.circle && state.auth_status == "CHECKING TOKEN")
            {
                client.cancel_discord_link();
                g_login_view = LoginView::Qr;
            }
            else if (edges.circle)
            {
                g_page = Page::Chat;
            }
        }
        else if (edges.circle)
        {
            client.cancel_discord_link();
        }
        return;
    }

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
            const int rows = static_cast<int>(std::min<std::size_t>(state.guilds.size(), 9)) + 1;
            g_server_row = (g_server_row + direction + rows) % rows;
        }
        else if (g_focus == 1)
        {
            const int rows = static_cast<int>(std::min<std::size_t>(state.channels.size(), 12)) + 1;
            g_channel_row = (g_channel_row + direction + rows) % rows;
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
            const std::size_t count = std::min<std::size_t>(state.guilds.size(), 9);
            if (static_cast<std::size_t>(g_server_row) < count)
            {
                g_selected_server = state.guilds[static_cast<std::size_t>(g_server_row)].id;
                g_selected_text_channel.clear();
                g_channel_row = 0;
                client.request_channels(g_selected_server);
            }
            else if (!state.discord_linked)
            {
                show_login_options();
            }
            else
            {
                client.request_guilds();
                set_notice("REFRESHING SERVERS");
            }
        }
        else if (g_focus == 1)
        {
            const std::size_t count = std::min<std::size_t>(state.channels.size(), 12);
            if (!state.discord_linked && count == 0)
            {
                show_login_options();
            }
            else if (static_cast<std::size_t>(g_channel_row) < count)
            {
                const yap::Channel &channel = state.channels[static_cast<std::size_t>(g_channel_row)];
                if (channel.voice)
                {
                    const std::string guild = !g_selected_server.empty() ? g_selected_server
                                                                          : guild_id(state);
                    const unsigned long long guild_number = std::strtoull(guild.c_str(), nullptr, 10);
                    const unsigned long long channel_number =
                        std::strtoull(channel.id.c_str(), nullptr, 10);
                    if (guild_number == 0 || channel_number == 0)
                    {
                        set_notice("SERVER OR CHANNEL ID IS INVALID");
                        return;
                    }
                    g_selected_text_channel.clear();
                    g_page = Page::Voice;
                    g_focus = 2;
                    g_selected = 0;
                    client.join(guild_number, channel_number, channel.name);
                }
                else
                {
                    g_selected_text_channel = channel.id;
                    g_page = Page::Chat;
                    g_last_history_request = now_ms();
                    client.request_messages(channel.id);
                }
            }
            else
            {
                g_keyboard_mode = KeyboardMode::VoiceIds;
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
            else if (!g_selected_text_channel.empty() && state.discord_linked)
            {
                g_keyboard_mode = KeyboardMode::Message;
                g_chat_draft.clear();
                g_screen = Screen::Keyboard;
                g_row = 0;
                g_col = 0;
            }
            else
            {
                set_notice("SELECT A DISCORD TEXT CHANNEL");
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
        if (g_page == Page::Chat && state.discord_linked && !g_selected_text_channel.empty())
        {
            g_keyboard_mode = KeyboardMode::Message;
            g_chat_draft.clear();
            g_screen = Screen::Keyboard;
        }
        else if (g_page == Page::Chat && !state.discord_linked)
        {
            show_login_options();
        }
        else if (g_page == Page::Voice)
        {
            g_keyboard_mode = KeyboardMode::VoiceIds;
            g_field = 0;
            g_screen = Screen::Keyboard;
        }
        else
        {
            set_notice("SELECT A CHANNEL FIRST");
        }
        g_row = 0;
        g_col = 0;
    }
}

void handle_keyboard(const yap::PadState &edges, yap::Client &client)
{
    const bool token = g_keyboard_mode == KeyboardMode::Token;
    if (g_keyboard_mode == KeyboardMode::VoiceIds && edges.l1)
    {
        g_field = (g_field + 2) % 3;
    }
    if (g_keyboard_mode == KeyboardMode::VoiceIds && edges.r1)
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
        g_keyboard_mode = KeyboardMode::VoiceIds;
        if (g_login_view == LoginView::Choose)
        {
            clear_discord_token();
        }
    }
    if (edges.options)
    {
        if (g_keyboard_mode == KeyboardMode::Message)
        {
            send_typed_message(client);
        }
        else if (g_keyboard_mode == KeyboardMode::Token)
        {
            submit_discord_token(client);
        }
        else
        {
            join_typed(client);
        }
    }
    if (!edges.cross)
    {
        return;
    }
    if (g_row < 4)
    {
        char value = kRows[g_row][g_col];
        if (g_keyboard_mode == KeyboardMode::Token &&
            std::isalpha(static_cast<unsigned char>(value)) != 0)
        {
            value = static_cast<char>(g_token_lowercase
                                          ? std::tolower(static_cast<unsigned char>(value))
                                          : std::toupper(static_cast<unsigned char>(value)));
        }
        type_char(value);
        return;
    }
    switch (g_col)
    {
    case 0:
        if (g_keyboard_mode == KeyboardMode::Token)
        {
            g_token_lowercase = !g_token_lowercase;
        }
        else if (g_keyboard_mode == KeyboardMode::Message || g_field == 2)
        {
            type_char(' ');
        }
        break;
    case 1:
        pop_char();
        break;
    case 2:
        if (g_keyboard_mode == KeyboardMode::Message)
        {
            g_chat_draft.clear();
        }
        else if (g_keyboard_mode == KeyboardMode::Token)
        {
            clear_discord_token();
        }
        else
        {
            g_fields[g_field].clear();
        }
        break;
    case 3:
        g_screen = Screen::Main;
        g_keyboard_mode = KeyboardMode::VoiceIds;
        if (token)
        {
            clear_discord_token();
            g_page = Page::Link;
            g_login_view = LoginView::Choose;
        }
        break;
    case 4:
        if (g_keyboard_mode == KeyboardMode::Message)
        {
            send_typed_message(client);
        }
        else if (g_keyboard_mode == KeyboardMode::Token)
        {
            submit_discord_token(client);
        }
        else
        {
            join_typed(client);
        }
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
    if (g_page == Page::Link && state.qr_width > 0)
    {
        g_login_view = LoginView::Qr;
    }
    if (g_page == Page::Link && state.auth_status == "CHECKING TOKEN" && state.qr_width == 0)
    {
        g_login_view = LoginView::Choose;
    }
    if (g_page == Page::Link &&
        (state.auth_status == "FAILED" || state.auth_status == "CANCELLED") &&
        g_screen == Screen::Main)
    {
        g_login_view = LoginView::Choose;
    }
    if (g_page == Page::Link && state.discord_linked)
    {
        g_page = Page::Chat;
        g_focus = 0;
    }
    if (state.discord_linked && g_selected_server.empty() && !state.guilds.empty())
    {
        g_selected_server = state.guilds.front().id;
        g_client->request_channels(g_selected_server);
    }
    if (g_page == Page::Chat && state.discord_linked && !g_selected_text_channel.empty() &&
        now_ms() - g_last_history_request >= 5000)
    {
        g_last_history_request = now_ms();
        g_client->request_messages(g_selected_text_channel);
    }
    const yap::PadState edges = g_pad.poll();

    if (g_screen == Screen::Keyboard)
    {
        handle_keyboard(edges, *g_client);
        draw_keyboard(canvas);
        return;
    }

    handle_main(edges, *g_client, state);

    canvas.clear(kBackground);
    if (g_page == Page::Link && g_login_view == LoginView::Choose)
    {
        canvas.text(90, 34, "YAPFAST", 6, kText);
        canvas.text(94, 94, "DISCORD SIGN-IN", 2, kDim);
        draw_link_view(canvas, state);
        draw_footer(canvas);
        draw_notice(canvas, state);
        return;
    }
    draw_server_rail(canvas, state);
    draw_channel_sidebar(canvas, state);
    draw_header(canvas, state);
    if (g_page == Page::Link)
    {
        draw_link_view(canvas, state);
    }
    else if (g_page == Page::Chat)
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
    client.request_guilds();
    client.poll();
    ps5::demo::run(draw_scene, "YAPFAST PS5 READY");
}
