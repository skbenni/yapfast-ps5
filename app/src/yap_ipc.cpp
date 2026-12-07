#include "yap_ipc.hpp"

#include <arpa/inet.h>
#include <netinet/in.h>
#include <sys/socket.h>
#include <sys/time.h>
#include <time.h>
#include <unistd.h>

#include <algorithm>
#include <chrono>
#include <cstdlib>
#include <cstring>
#include <utility>

#include "yap_wire.hpp"

extern "C" int open(const char *path, int flags, ...);

namespace yap
{
namespace
{
constexpr unsigned short kPort = 17777;
constexpr const char *kTokenPath = "/data/yapfast/token";
constexpr std::size_t kMaxPartial = 2u << 20;

std::string read_text(const char *path, std::size_t limit)
{
    std::string text;
    int descriptor = open(path, 0);
    if (descriptor < 0)
    {
        return text;
    }
    char buffer[4096];
    long count = 0;
    while ((count = read(descriptor, buffer, sizeof buffer)) > 0)
    {
        text.append(buffer, static_cast<std::size_t>(count));
        if (text.size() > limit)
        {
            break;
        }
    }
    close(descriptor);
    return text;
}

std::string trim(std::string value)
{
    while (!value.empty() && (value.back() == '\n' || value.back() == '\r' || value.back() == ' '))
    {
        value.pop_back();
    }
    return value;
}

int connect_to(unsigned short port)
{
    int descriptor = socket(AF_INET, SOCK_STREAM, 0);
    if (descriptor < 0)
    {
        return -1;
    }
#ifdef SO_NOSIGPIPE
    int one = 1;
    setsockopt(descriptor, SOL_SOCKET, SO_NOSIGPIPE, &one, sizeof one);
#endif
    sockaddr_in address{};
    address.sin_family = AF_INET;
    address.sin_port = htons(port);
    address.sin_addr.s_addr = htonl(0x7F000001u);
    if (connect(descriptor, reinterpret_cast<sockaddr *>(&address), sizeof address) < 0)
    {
        close(descriptor);
        return -1;
    }
    timeval send_timeout{};
    send_timeout.tv_sec = 5;
    setsockopt(descriptor, SOL_SOCKET, SO_SNDTIMEO, &send_timeout, sizeof send_timeout);
    return descriptor;
}

bool send_all(int descriptor, const char *data, std::size_t size)
{
    std::size_t sent = 0;
    while (sent < size)
    {
        const long written = send(descriptor, data + sent, size - sent, 0);
        if (written <= 0)
        {
            return false;
        }
        sent += static_cast<std::size_t>(written);
    }
    return true;
}

unsigned long long now_ms()
{
    using namespace std::chrono;
    return static_cast<unsigned long long>(
        duration_cast<milliseconds>(steady_clock::now().time_since_epoch()).count());
}
} // namespace

Client::~Client()
{
    disconnect();
    for (std::string &command : pending_)
    {
        wire::wipe(command);
    }
}

void Client::poll()
{
    connect_if_needed();
    if (fd_ >= 0)
    {
        pump_commands();
    }
    if (fd_ >= 0)
    {
        pump_receive();
    }
    const unsigned long long now = now_ms();
    for (auto it = state_.typing.begin(); it != state_.typing.end();)
    {
        auto &list = it->second;
        list.erase(std::remove_if(list.begin(), list.end(), [now](const Typing &t) { return t.until <= now; }),
                   list.end());
        it = list.empty() ? state_.typing.erase(it) : std::next(it);
    }
}

void Client::connect_if_needed()
{
    if (fd_ >= 0 || state_.outdated)
    {
        return;
    }
    const unsigned long long now = now_ms();
    if (last_attempt_ != 0 && now - last_attempt_ < 2000)
    {
        return;
    }
    last_attempt_ = now;

    fd_ = connect_to(kPort);
    if (fd_ < 0)
    {
        state_.linked = false;
        return;
    }

    std::string token = trim(read_text(kTokenPath, 4096));
    hello_seq_ = seq_++;
    std::string hello = "C " + std::to_string(hello_seq_) + " hello " + std::to_string(kProtocolVersion) + " " +
                        (token.empty() ? std::string("missing") : token) + " ps5-app";
    send_line(hello);
    wire::wipe(hello);
    wire::wipe(token);
    state_.linked = fd_ >= 0;
}

void Client::send_line(const std::string &line)
{
    if (fd_ < 0)
    {
        return;
    }
    if (!send_all(fd_, line.data(), line.size()) || !send_all(fd_, "\n", 1))
    {
        disconnect();
    }
}

void Client::pump_commands()
{
    std::size_t sent = 0;
    for (; sent < pending_.size(); ++sent)
    {
        send_line(pending_[sent]);
        if (fd_ < 0)
        {
            // Keep the command that failed and those after it for the next connection.
            break;
        }
        wire::wipe(pending_[sent]);
    }
    pending_.erase(pending_.begin(), pending_.begin() + static_cast<long>(sent));
}

void Client::pump_receive()
{
    char buffer[16384];
    for (int rounds = 0; rounds < 64; ++rounds)
    {
        const long count = recv(fd_, buffer, sizeof buffer, MSG_DONTWAIT);
        if (count > 0)
        {
            partial_.append(buffer, static_cast<std::size_t>(count));
            std::size_t start = 0;
            for (std::size_t index = 0; index < partial_.size(); ++index)
            {
                if (partial_[index] == '\n')
                {
                    handle_line(partial_.substr(start, index - start));
                    start = index + 1;
                    if (fd_ < 0)
                    {
                        return;
                    }
                }
            }
            partial_.erase(0, start);
            if (partial_.size() > kMaxPartial)
            {
                partial_.clear();
            }
            continue;
        }
        if (count == 0)
        {
            disconnect();
        }
        break;
    }
}

void Client::handle_line(const std::string &line)
{
    const std::vector<std::string> tokens = wire::split(line);
    if (tokens.size() < 3 || tokens[0] != "S")
    {
        return;
    }
    if (tokens[1] != "0")
    {
        const bool hello = tokens[1] == std::to_string(hello_seq_);
        if (tokens[2] == "err")
        {
            const std::string code = tokens.size() > 3 ? tokens[3] : "";
            state_.last_error = tokens.size() > 4 ? wire::unescape(tokens[4]) : code.empty() ? "daemon error" : code;
            if (hello)
            {
                state_.outdated = code == "version" || code == "auth";
                disconnect();
            }
        }
        else if (tokens[2] == "ok")
        {
            if (hello)
            {
                state_.daemon_version = tokens.size() > 3 ? tokens[3] : "";
                state_.outdated = false;
                queue("me");
            }
            else
            {
                state_.last_error.clear();
            }
        }
        return;
    }
    handle_event(tokens);
}

ChatMessage parse_message(const std::vector<std::string> &tokens, std::size_t first)
{
    ChatMessage message;
    const auto at = [&](std::size_t index) {
        return first + index < tokens.size() ? wire::unescape(tokens[first + index]) : std::string{};
    };
    message.id = at(0);
    message.author_id = at(1);
    message.author = at(2);
    message.avatar = at(3);
    message.timestamp = at(4);
    const std::string flags = at(5);
    message.edited = flags.find('e') != std::string::npos;
    message.mine = flags.find('m') != std::string::npos;
    message.pinned = flags.find('p') != std::string::npos;
    message.system = flags.find('s') != std::string::npos;
    message.mentions_me = flags.find('@') != std::string::npos;
    message.content = at(6);
    message.reply_author = at(7);
    message.reply_text = at(8);
    for (std::string &name : wire::split_on(at(9), '\n'))
    {
        if (!name.empty())
        {
            message.attachments.push_back(std::move(name));
        }
    }
    for (const std::string &entry : wire::split_on(at(10), '\n'))
    {
        const std::vector<std::string> parts = wire::split_on(entry, '\t');
        if (parts.size() >= 3)
        {
            message.reactions.push_back({parts[2], std::atoi(parts[0].c_str()), parts[1] == "1"});
        }
    }
    return message;
}

namespace
{
ChannelKind channel_kind(const std::string &kind)
{
    if (kind == "voice")
        return ChannelKind::Voice;
    if (kind == "news")
        return ChannelKind::News;
    if (kind == "stage")
        return ChannelKind::Stage;
    if (kind == "forum")
        return ChannelKind::Forum;
    if (kind == "category")
        return ChannelKind::Category;
    return ChannelKind::Text;
}

FriendKind friend_kind(const std::string &kind)
{
    if (kind == "incoming")
        return FriendKind::Incoming;
    if (kind == "outgoing")
        return FriendKind::Outgoing;
    if (kind == "blocked")
        return FriendKind::Blocked;
    return FriendKind::Friend;
}

VoiceMember voice_member(const std::vector<std::string> &tokens)
{
    const auto at = [&](std::size_t index) {
        return index < tokens.size() ? wire::unescape(tokens[index]) : std::string{};
    };
    VoiceMember member;
    member.channel = at(3);
    member.user_id = at(4);
    member.name = at(5);
    member.avatar = at(6);
    const std::string flags = at(7);
    member.muted = flags.find('m') != std::string::npos;
    member.deafened = flags.find('d') != std::string::npos;
    member.streaming = flags.find('s') != std::string::npos;
    return member;
}

void set_unread(State &state, const std::string &id, bool unread, int mentions)
{
    for (Channel &channel : state.channels)
    {
        if (channel.id == id)
        {
            channel.unread = unread;
            channel.mentions = mentions;
        }
    }
    for (DirectMessage &dm : state.dms)
    {
        if (dm.id == id)
        {
            dm.unread = unread;
            dm.mentions = mentions;
        }
    }
}
} // namespace

void Client::handle_event(const std::vector<std::string> &tokens)
{
    const std::string &verb = tokens[2];
    const std::size_t n = tokens.size();
    const auto arg = [&](std::size_t index) {
        return 3 + index < n ? wire::unescape(tokens[3 + index]) : std::string{};
    };

    if (verb == "auth_qr" && n >= 4)
    {
        state_.qr_width = static_cast<unsigned>(std::strtoul(tokens[3].c_str(), nullptr, 10));
        state_.qr_bits = arg(1);
        if (state_.qr_width == 0)
        {
            state_.auth_url.clear();
        }
    }
    else if (verb == "auth_url" && n >= 4)
    {
        state_.auth_url = arg(0);
    }
    else if (verb == "auth_status" && n >= 4)
    {
        state_.auth_status = arg(0);
        state_.last_error.clear();
        const bool was_linked = state_.discord_linked;
        state_.discord_linked = state_.auth_status == "LINKED";
        if (state_.discord_linked && !was_linked)
        {
            queue("me");
            request_guilds();
            request_dms();
            request_friends();
        }
        if (state_.auth_status == "LOGGED OUT")
        {
            const std::string version = state_.daemon_version;
            state_ = State{};
            state_.linked = fd_ >= 0;
            state_.daemon_version = version;
            state_.auth_status = "LOGGED OUT";
        }
    }
    else if (verb == "auth_log" && n >= 4)
    {
        std::string line = arg(0);
        if (line.find("===== ") != std::string::npos && line.find("started") != std::string::npos)
            state_.auth_log.clear();
        state_.auth_log.push_back(std::move(line));
        if (state_.auth_log.size() > 400)
            state_.auth_log.erase(state_.auth_log.begin(), state_.auth_log.begin() + 100);
    }
    else if ((verb == "auth_error" || verb == "text_error") && n >= 4)
    {
        state_.last_error = arg(0);
        state_.messages_loading = false;
        state_.older_loading = false;
        state_.channels_loading = false;
        state_.pins_loading = false;
        if (verb == "auth_error")
        {
            state_.auth_status = "FAILED";
            state_.qr_width = 0;
            state_.qr_bits.clear();
        }
    }
    else if (verb == "me" && n >= 4)
    {
        state_.me = {arg(0), arg(1), arg(2), arg(3), arg(4).empty() ? "online" : arg(4)};
        state_.discord_linked = !state_.me.id.empty();
    }
    else if (verb == "gateway" && n >= 4)
    {
        state_.gateway = arg(0);
    }
    else if (verb == "guilds_begin")
    {
        incoming_guilds_.clear();
    }
    else if (verb == "guild" && n >= 5)
    {
        incoming_guilds_.push_back({arg(0), arg(1), arg(2), arg(3) == "1", std::atoi(arg(4).c_str())});
    }
    else if (verb == "guilds_end")
    {
        state_.guilds = std::move(incoming_guilds_);
        incoming_guilds_.clear();
        state_.guilds_loaded = true;
        state_.discord_linked = true;
    }
    else if (verb == "guild_unread" && n >= 6)
    {
        for (Guild &guild : state_.guilds)
        {
            if (guild.id == arg(0))
            {
                guild.unread = arg(1) == "1";
                guild.mentions = std::atoi(arg(2).c_str());
            }
        }
    }
    else if (verb == "dms_begin")
    {
        incoming_dms_.clear();
    }
    else if (verb == "dm" && n >= 5)
    {
        DirectMessage dm;
        dm.id = arg(0);
        dm.name = arg(1);
        dm.user_id = arg(2);
        dm.avatar = arg(3);
        dm.status = arg(4);
        dm.unread = arg(5) == "1";
        dm.mentions = std::atoi(arg(6).c_str());
        dm.group = arg(7) == "1";
        incoming_dms_.push_back(std::move(dm));
    }
    else if (verb == "dms_end")
    {
        state_.dms = std::move(incoming_dms_);
        incoming_dms_.clear();
        state_.dms_loaded = true;
    }
    else if (verb == "friends_begin")
    {
        incoming_friends_.clear();
    }
    else if (verb == "friend" && n >= 4)
    {
        incoming_friends_.push_back({arg(0), arg(1), arg(2), arg(3), friend_kind(arg(4)), arg(5)});
    }
    else if (verb == "friends_end")
    {
        state_.friends = std::move(incoming_friends_);
        incoming_friends_.clear();
        state_.friends_loaded = true;
    }
    else if (verb == "presence" && n >= 5)
    {
        for (DirectMessage &dm : state_.dms)
        {
            if (dm.user_id == arg(0))
                dm.status = arg(1);
        }
        for (Friend &item : state_.friends)
        {
            if (item.user_id == arg(0))
                item.status = arg(1);
        }
        if (state_.me.id == arg(0))
            state_.me.status = arg(1);
    }
    else if (verb == "channels_begin")
    {
        incoming_channel_ = arg(0);
        incoming_channels_.clear();
        incoming_voice_.clear();
    }
    else if (verb == "channel" && n >= 6)
    {
        Channel channel;
        channel.id = arg(0);
        channel.name = arg(1);
        channel.kind = channel_kind(arg(2));
        channel.parent = arg(3);
        channel.unread = arg(4) == "1";
        channel.mentions = std::atoi(arg(5).c_str());
        channel.topic = arg(6);
        incoming_channels_.push_back(std::move(channel));
    }
    else if (verb == "channels_end")
    {
        // Only the server the app still shows; an older answer is dropped.
        if (arg(0) == state_.channels_guild)
        {
            state_.channels = std::move(incoming_channels_);
            state_.voice_members = std::move(incoming_voice_);
            state_.channels_loading = false;
        }
        incoming_channels_.clear();
        incoming_voice_.clear();
    }
    else if (verb == "voice_begin")
    {
        incoming_channel_ = arg(0);
        incoming_voice_.clear();
    }
    else if (verb == "voice_member" && n >= 6)
    {
        incoming_voice_.push_back(voice_member(tokens));
    }
    else if (verb == "voice_end")
    {
        if (arg(0) == state_.channels_guild)
        {
            state_.voice_members = std::move(incoming_voice_);
        }
        incoming_voice_.clear();
    }
    else if (verb == "channel_unread" && n >= 6)
    {
        set_unread(state_, arg(0), arg(1) == "1", std::atoi(arg(2).c_str()));
    }
    else if (verb == "messages_begin" && n >= 4)
    {
        incoming_channel_ = arg(0);
        incoming_older_ = arg(1) == "older";
        incoming_messages_.clear();
    }
    else if (verb == "message" && n >= 5)
    {
        if (arg(0) == incoming_channel_)
        {
            incoming_messages_.push_back(parse_message(tokens, 4));
        }
    }
    else if (verb == "messages_end" && n >= 4)
    {
        if (arg(0) == state_.messages_channel && arg(0) == incoming_channel_)
        {
            if (incoming_older_)
            {
                state_.messages.insert(state_.messages.begin(), incoming_messages_.begin(),
                                       incoming_messages_.end());
                state_.older_loading = false;
            }
            else
            {
                state_.messages = std::move(incoming_messages_);
                state_.messages_loading = false;
            }
            state_.messages_more = arg(1) == "1";
            ++state_.messages_revision;
        }
        incoming_messages_.clear();
    }
    else if (verb == "message_up" && n >= 5)
    {
        if (arg(0) == state_.messages_channel)
        {
            ChatMessage message = parse_message(tokens, 4);
            const auto found = std::find_if(state_.messages.begin(), state_.messages.end(),
                                            [&](const ChatMessage &m) { return m.id == message.id; });
            auto &typing = state_.typing[arg(0)];
            typing.erase(std::remove_if(typing.begin(), typing.end(),
                                        [&](const Typing &t) { return t.user_id == message.author_id; }),
                         typing.end());
            if (found != state_.messages.end())
            {
                *found = std::move(message);
            }
            else
            {
                state_.messages.push_back(std::move(message));
                if (state_.messages.size() > 400)
                {
                    state_.messages.erase(state_.messages.begin());
                }
            }
            ++state_.messages_revision;
        }
    }
    else if (verb == "message_del" && n >= 5)
    {
        if (arg(0) == state_.messages_channel)
        {
            const std::string id = arg(1);
            state_.messages.erase(std::remove_if(state_.messages.begin(), state_.messages.end(),
                                                 [&](const ChatMessage &m) { return m.id == id; }),
                                  state_.messages.end());
            ++state_.messages_revision;
        }
    }
    else if (verb == "pins_begin")
    {
        incoming_pins_.clear();
    }
    else if (verb == "pin" && n >= 5)
    {
        incoming_pins_.push_back(parse_message(tokens, 4));
    }
    else if (verb == "pins_end" && n >= 4)
    {
        if (arg(0) == state_.pins_channel)
        {
            state_.pins = std::move(incoming_pins_);
            state_.pins_loading = false;
        }
        incoming_pins_.clear();
    }
    else if (verb == "typing" && n >= 5)
    {
        if (arg(1) != state_.me.id)
        {
            auto &list = state_.typing[arg(0)];
            const unsigned long long until = now_ms() + 9000;
            const auto found = std::find_if(list.begin(), list.end(), [&](const Typing &t) { return t.user_id == arg(1); });
            if (found != list.end())
                found->until = until;
            else
                list.push_back({arg(1), arg(2), until});
        }
    }
    else if (verb == "notify" && n >= 4)
    {
        if (state_.toasts.size() < 8)
        {
            state_.toasts.push_back({arg(0), arg(1), arg(2)});
        }
    }
    else if (verb == "dm_open" && n >= 4)
    {
        state_.open_channel = arg(0);
        request_dms();
    }
    else if (verb == "image" && n >= 7)
    {
        const std::string key = arg(0);
        const int w = std::atoi(tokens[4].c_str());
        const int h = std::atoi(tokens[5].c_str());
        const std::string &hex = tokens[6];
        if (w > 0 && h > 0 && w <= 256 && h <= 256 && hex.size() == static_cast<std::size_t>(w) * h * 6)
        {
            auto picture = std::make_shared<gfx::Image>();
            picture->w = w;
            picture->h = h;
            picture->px.resize(static_cast<std::size_t>(w) * h);
            bool valid = true;
            for (std::size_t i = 0; i < picture->px.size() && valid; ++i)
            {
                std::uint32_t value = 0;
                for (std::size_t d = 0; d < 6; ++d)
                {
                    const int nibble = wire::hex_value(hex[i * 6 + d]);
                    if (nibble < 0)
                    {
                        valid = false;
                        break;
                    }
                    value = (value << 4) | static_cast<std::uint32_t>(nibble);
                }
                picture->px[i] = value;
            }
            if (valid)
            {
                images_[key] = std::move(picture);
            }
        }
    }
    else if (verb == "voice_engine" && n >= 4)
    {
        state_.voice_engine = tokens[3];
    }
    else if (verb == "state" && n >= 9)
    {
        state_.call_state = tokens[3];
        state_.call_guild = std::strtoull(tokens[4].c_str(), nullptr, 10);
        state_.call_channel = std::strtoull(tokens[5].c_str(), nullptr, 10);
        state_.call_channel_name = wire::unescape(tokens[6]);
        state_.muted = tokens[7] == "1";
        state_.deafened = tokens[8] == "1";
        state_.call_since = n > 9 ? std::strtoull(tokens[9].c_str(), nullptr, 10) : 0;
    }
    else if (verb == "part" && n >= 9)
    {
        Participant participant;
        participant.id = std::strtoull(tokens[3].c_str(), nullptr, 10);
        participant.name = wire::unescape(tokens[4]);
        participant.muted = tokens[5] == "1";
        participant.deafened = tokens[6] == "1";
        participant.speaking = tokens[7] == "1";
        participant.volume = std::atoi(tokens[8].c_str());
        incoming_.push_back(participant);
    }
    else if (verb == "part_end")
    {
        state_.participants = std::move(incoming_);
        incoming_.clear();
    }
    else if (verb == "speaking" && n >= 4)
    {
        for (Participant &participant : state_.participants)
        {
            participant.speaking = false;
        }
        for (std::size_t index = 4; index < n; ++index)
        {
            const std::size_t colon = tokens[index].find(':');
            if (colon == std::string::npos)
            {
                continue;
            }
            const unsigned long long id = std::strtoull(tokens[index].substr(0, colon).c_str(), nullptr, 10);
            const int level = std::atoi(tokens[index].substr(colon + 1).c_str());
            for (Participant &participant : state_.participants)
            {
                if (participant.id == id)
                {
                    participant.speaking = level > 0;
                }
            }
        }
    }
}

void Client::disconnect()
{
    if (fd_ >= 0)
    {
        close(fd_);
    }
    fd_ = -1;
    state_.linked = false;
    state_.call_state = "idle";
    state_.gateway = "offline";
    partial_.clear();
    incoming_.clear();
}

void Client::queue(const std::string &verb, const std::vector<std::string> &args)
{
    std::string line = "C " + std::to_string(seq_++) + " " + verb;
    for (const std::string &value : args)
    {
        line += ' ';
        line += wire::escape(value);
    }
    pending_.push_back(std::move(line));
}

void Client::join_last()
{
    queue("join", {"0", "0", ""});
}

void Client::join(unsigned long long guild, unsigned long long channel, const std::string &name)
{
    queue("join", {std::to_string(guild), std::to_string(channel), name});
}

void Client::leave()
{
    queue("leave");
}

void Client::set_mute(bool muted)
{
    queue("mute", {muted ? "1" : "0"});
}

void Client::set_deafen(bool deafened)
{
    queue("deafen", {deafened ? "1" : "0"});
}

void Client::set_volume(unsigned long long user, int volume)
{
    queue("volume", {std::to_string(user), std::to_string(volume)});
}

void Client::link_discord()
{
    state_.last_error.clear();
    state_.auth_status.clear();
    state_.qr_width = 0;
    state_.qr_bits.clear();
    state_.auth_url.clear();
    queue("auth_start");
}

void Client::link_discord_token(const std::string &token)
{
    state_.last_error.clear();
    state_.auth_status = "CHECKING TOKEN";
    state_.qr_width = 0;
    state_.qr_bits.clear();
    state_.auth_url.clear();
    std::string escaped = wire::escape(token);
    std::string command = "C " + std::to_string(seq_++) + " auth_token " + escaped;
    wire::wipe(escaped);
    pending_.push_back(std::move(command));
}

void Client::link_discord_password(const std::string &login, const std::string &password)
{
    state_.last_error.clear();
    state_.auth_status = "CONNECTING";
    state_.qr_width = 0;
    state_.qr_bits.clear();
    state_.auth_url.clear();
    std::string user = wire::escape(login);
    std::string secret = wire::escape(password);
    std::string command = "C " + std::to_string(seq_++) + " auth_password " + user + " " + secret;
    wire::wipe(secret);
    pending_.push_back(std::move(command));
}

void Client::send_discord_mfa(const std::string &code)
{
    state_.auth_status = "CHECKING CODE";
    std::string escaped = wire::escape(code);
    std::string command = "C " + std::to_string(seq_++) + " auth_mfa " + escaped;
    wire::wipe(escaped);
    pending_.push_back(std::move(command));
}

void Client::link_discord_token_page()
{
    state_.last_error.clear();
    state_.auth_status = "OPEN TOKEN PAGE IN BROWSER";
    state_.qr_width = 0;
    state_.qr_bits.clear();
    state_.auth_url.clear();
    queue("auth_token_page");
}

void Client::cancel_discord_link()
{
    state_.auth_status = "CANCELLING";
    state_.qr_width = 0;
    state_.qr_bits.clear();
    state_.auth_url.clear();
    queue("auth_cancel");
}

void Client::logout()
{
    queue("logout");
}

void Client::request_guilds()
{
    queue("guilds");
}

void Client::request_dms()
{
    queue("dms");
}

void Client::request_friends()
{
    queue("friends");
}

void Client::request_channels(const std::string &guild)
{
    if (state_.channels_guild != guild)
    {
        state_.channels.clear();
        state_.voice_members.clear();
    }
    state_.channels_guild = guild;
    state_.channels_loading = true;
    queue("channels", {guild});
}

void Client::request_messages(const std::string &channel)
{
    if (state_.messages_channel != channel)
    {
        state_.messages.clear();
        state_.messages_more = false;
        ++state_.messages_revision;
    }
    state_.messages_channel = channel;
    state_.messages_loading = true;
    state_.older_loading = false;
    queue("history", {channel});
}

void Client::request_older(const std::string &channel, const std::string &before)
{
    if (state_.older_loading || channel != state_.messages_channel)
    {
        return;
    }
    state_.older_loading = true;
    queue("older", {channel, before});
}

void Client::request_pins(const std::string &channel)
{
    state_.pins_channel = channel;
    state_.pins.clear();
    state_.pins_loading = true;
    queue("pins", {channel});
}

void Client::send_message(const std::string &channel, const std::string &content, const std::string &reply_to)
{
    if (reply_to.empty())
        queue("message", {channel, content});
    else
        queue("message", {channel, content, reply_to});
}

void Client::edit_message(const std::string &channel, const std::string &message, const std::string &content)
{
    queue("edit", {channel, message, content});
}

void Client::delete_message(const std::string &channel, const std::string &message)
{
    queue("delete", {channel, message});
}

void Client::react(const std::string &channel, const std::string &message, const std::string &emoji, bool add)
{
    queue("react", {channel, message, emoji, add ? "1" : "0"});
}

void Client::typing(const std::string &channel)
{
    queue("typing", {channel});
}

void Client::ack(const std::string &channel, const std::string &message)
{
    queue("ack", {channel, message});
}

void Client::open_dm(const std::string &user)
{
    queue("open_dm", {user});
}

void Client::set_status(const std::string &status)
{
    state_.me.status = status;
    queue("set_status", {status});
}

void Client::focus(const std::string &guild, const std::string &channel)
{
    queue("focus", {guild.empty() ? "0" : guild, channel.empty() ? "0" : channel});
}

void Client::accept_friend(const std::string &user, bool accept)
{
    queue("friend_accept", {user, accept ? "1" : "0"});
}

gfx::ImageRef Client::image(const std::string &kind, const std::string &id, const std::string &hash)
{
    if (id.empty() || hash.empty())
    {
        return {};
    }
    const std::string key = kind + ":" + id + ":" + hash;
    const auto found = images_.find(key);
    if (found != images_.end())
    {
        return found->second;
    }
    if (requested_images_.insert(key).second && fd_ >= 0)
    {
        queue("image", {kind, id, hash});
    }
    else if (fd_ < 0)
    {
        requested_images_.erase(key);
    }
    return {};
}
} // namespace yap
