#include "yap_ipc.hpp"

#include <arpa/inet.h>
#include <netinet/in.h>
#include <sys/socket.h>
#include <sys/time.h>
#include <time.h>
#include <unistd.h>

#include <algorithm>
#include <cstdlib>
#include <cstring>
#include <utility>

extern "C" int open(const char *path, int flags, ...);

namespace yap
{
namespace
{
constexpr int kProtocol = 1;
constexpr unsigned short kPort = 17777;
constexpr const char *kTokenPath = "/data/yapfast/token";

std::string read_text(const char *path, std::size_t limit)
{
    std::string text;
    int descriptor = open(path, 0);
    if (descriptor < 0)
    {
        return text;
    }
    char buffer[65536];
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

std::vector<std::string> split(const std::string &line)
{
    std::vector<std::string> tokens;
    std::string current;
    bool ended_with_space = false;
    for (char character : line)
    {
        if (character == ' ')
        {
            tokens.push_back(current);
            current.clear();
            ended_with_space = true;
        }
        else if (character != '\r' && character != '\n')
        {
            current.push_back(character);
            ended_with_space = false;
        }
    }
    if (!ended_with_space)
    {
        tokens.push_back(current);
    }
    return tokens;
}

std::string unescape(const std::string &value)
{
    std::string out;
    out.reserve(value.size());
    for (std::size_t index = 0; index < value.size(); ++index)
    {
        if (value[index] == '%' && index + 2 < value.size())
        {
            char hex[3] = {value[index + 1], value[index + 2], 0};
            char *end = nullptr;
            long byte = std::strtol(hex, &end, 16);
            if (end && *end == 0)
            {
                out.push_back(static_cast<char>(byte));
                index += 2;
                continue;
            }
        }
        out.push_back(value[index]);
    }
    return out;
}

std::string escape(const std::string &value)
{
    static const char *digits = "0123456789ABCDEF";
    std::string out;
    for (unsigned char byte : value)
    {
        if ((byte >= 'A' && byte <= 'Z') || (byte >= 'a' && byte <= 'z') || (byte >= '0' && byte <= '9') ||
            byte == '.' || byte == '_' || byte == '-')
        {
            out.push_back(static_cast<char>(byte));
        }
        else
        {
            out.push_back('%');
            out.push_back(digits[byte >> 4]);
            out.push_back(digits[byte & 0xF]);
        }
    }
    return out;
}

void wipe(std::string &value)
{
    std::fill(value.begin(), value.end(), '\0');
    value.clear();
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
    timeval timeout{};
    timeout.tv_sec = 0;
    timeout.tv_usec = 50 * 1000;
    setsockopt(descriptor, SOL_SOCKET, SO_RCVTIMEO, &timeout, sizeof timeout);
    timeval send_timeout{};
    send_timeout.tv_sec = 10;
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
} // namespace

Client::~Client()
{
    disconnect();
    for (std::string &command : pending_)
    {
        wipe(command);
    }
}

void Client::poll()
{
    connect_if_needed();
    if (fd_ < 0)
    {
        return;
    }
    pump_commands();
    pump_receive();
}

void Client::connect_if_needed()
{
    if (fd_ >= 0)
    {
        return;
    }
    const unsigned long long now = static_cast<unsigned long long>(time(nullptr));
    if (now - last_attempt_ < 2)
    {
        return;
    }
    last_attempt_ = now;

    fd_ = connect_to(kPort);
    if (fd_ < 0)
    {
        snapshot_.linked = false;
        return;
    }

    const std::string token = trim(read_text(kTokenPath, 1u << 20));
    send_line("C " + std::to_string(seq_++) + " hello " + std::to_string(kProtocol) + " " +
              (token.empty() ? std::string("missing") : token) + " ps5-app");
    snapshot_.linked = true;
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
    for (std::string &command : pending_)
    {
        send_line(command);
        if (fd_ < 0)
        {
            break;
        }
    }
    if (fd_ >= 0)
    {
        for (std::string &command : pending_)
        {
            wipe(command);
        }
        pending_.clear();
    }
}

void Client::pump_receive()
{
    char buffer[4096];
    for (;;)
    {
        const long count = recv(fd_, buffer, sizeof buffer, 0);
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
                }
            }
            partial_.erase(0, start);
            if (partial_.size() > 64 * 1024)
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
    const std::vector<std::string> tokens = split(line);
    if (tokens.size() < 3 || tokens[0] != "S")
    {
        return;
    }
    if (tokens[1] != "0")
    {
        if (tokens[2] == "err")
        {
            snapshot_.last_error = tokens.size() > 4 ? unescape(tokens[4])
                                   : tokens.size() > 3 ? tokens[3]
                                                       : "daemon error";
        }
        else if (tokens[2] == "ok")
        {
            snapshot_.last_error.clear();
        }
        return;
    }
    const std::string &verb = tokens[2];
    if (verb == "auth_qr" && tokens.size() >= 4)
    {
        snapshot_.qr_width = static_cast<unsigned>(std::strtoul(tokens[3].c_str(), nullptr, 10));
        snapshot_.qr_bits = tokens.size() > 4 ? unescape(tokens[4]) : std::string{};
        if (snapshot_.qr_width == 0)
        {
            snapshot_.auth_url.clear();
        }
    }
    else if (verb == "auth_url" && tokens.size() >= 4)
    {
        snapshot_.auth_url = unescape(tokens[3]);
    }
    else if (verb == "auth_status" && tokens.size() >= 4)
    {
        snapshot_.auth_status = unescape(tokens[3]);
        snapshot_.last_error.clear();
        snapshot_.discord_linked = snapshot_.auth_status == "LINKED";
        if (snapshot_.discord_linked)
        {
            request_guilds();
        }
    }
    else if ((verb == "auth_error" || verb == "text_error") && tokens.size() >= 4)
    {
        snapshot_.last_error = unescape(tokens[3]);
        if (verb == "auth_error")
        {
            snapshot_.auth_status = "FAILED";
            snapshot_.qr_width = 0;
            snapshot_.qr_bits.clear();
        }
    }
    else if (verb == "guilds_begin")
    {
        snapshot_.guilds.clear();
        snapshot_.discord_linked = true;
    }
    else if (verb == "guild" && tokens.size() >= 5)
    {
        snapshot_.guilds.push_back({unescape(tokens[3]), unescape(tokens[4])});
    }
    else if (verb == "channels_begin")
    {
        snapshot_.channels.clear();
    }
    else if (verb == "channel" && tokens.size() >= 6)
    {
        snapshot_.channels.push_back(
            {unescape(tokens[3]), unescape(tokens[4]), tokens[5] == "voice"});
    }
    else if (verb == "messages_begin")
    {
        snapshot_.messages.clear();
    }
    else if (verb == "message" && tokens.size() >= 7)
    {
        snapshot_.messages.push_back(
            {unescape(tokens[3]), unescape(tokens[4]), unescape(tokens[5]), unescape(tokens[6])});
    }
    else if (verb == "state" && tokens.size() >= 9)
    {
        snapshot_.state = tokens[3];
        snapshot_.guild = std::strtoull(tokens[4].c_str(), nullptr, 10);
        snapshot_.channel = std::strtoull(tokens[5].c_str(), nullptr, 10);
        snapshot_.channel_name = unescape(tokens[6]);
        snapshot_.muted = tokens[7] == "1";
        snapshot_.deafened = tokens[8] == "1";
        snapshot_.since = tokens.size() > 9 ? std::strtoull(tokens[9].c_str(), nullptr, 10) : 0;
    }
    else if (verb == "part" && tokens.size() >= 9)
    {
        Participant participant;
        participant.id = std::strtoull(tokens[3].c_str(), nullptr, 10);
        participant.name = unescape(tokens[4]);
        participant.muted = tokens[5] == "1";
        participant.deafened = tokens[6] == "1";
        participant.speaking = tokens[7] == "1";
        participant.volume = std::atoi(tokens[8].c_str());
        incoming_.push_back(participant);
    }
    else if (verb == "part_end")
    {
        snapshot_.participants = incoming_;
        incoming_.clear();
    }
    else if (verb == "speaking" && tokens.size() >= 4)
    {
        for (Participant &participant : snapshot_.participants)
        {
            participant.speaking = false;
        }
        for (std::size_t index = 4; index < tokens.size(); ++index)
        {
            const std::size_t colon = tokens[index].find(':');
            if (colon == std::string::npos)
            {
                continue;
            }
            const unsigned long long id = std::strtoull(tokens[index].substr(0, colon).c_str(), nullptr, 10);
            const int level = std::atoi(tokens[index].substr(colon + 1).c_str());
            for (Participant &participant : snapshot_.participants)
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
    snapshot_.linked = false;
    snapshot_.state = "idle";
    partial_.clear();
    incoming_.clear();
}

void Client::join_last()
{
    pending_.push_back("C " + std::to_string(seq_++) + " join 0 0 ");
}

void Client::join(unsigned long long guild, unsigned long long channel, const std::string &name)
{
    pending_.push_back("C " + std::to_string(seq_++) + " join " + std::to_string(guild) + " " +
                       std::to_string(channel) + " " + escape(name));
}

void Client::leave()
{
    pending_.push_back("C " + std::to_string(seq_++) + " leave");
}

void Client::set_mute(bool muted)
{
    pending_.push_back("C " + std::to_string(seq_++) + " mute " + (muted ? "1" : "0"));
}

void Client::set_deafen(bool deafened)
{
    pending_.push_back("C " + std::to_string(seq_++) + " deafen " + (deafened ? "1" : "0"));
}

void Client::set_volume(unsigned long long user, int volume)
{
    pending_.push_back("C " + std::to_string(seq_++) + " volume " + std::to_string(user) + " " +
                       std::to_string(volume));
}

void Client::link_discord()
{
    snapshot_.last_error.clear();
    snapshot_.auth_status.clear();
    snapshot_.qr_width = 0;
    snapshot_.qr_bits.clear();
    snapshot_.auth_url.clear();
    pending_.push_back("C " + std::to_string(seq_++) + " auth_start");
}

void Client::link_discord_token(const std::string &token)
{
    snapshot_.last_error.clear();
    snapshot_.auth_status = "CHECKING TOKEN";
    snapshot_.qr_width = 0;
    snapshot_.qr_bits.clear();
    snapshot_.auth_url.clear();
    std::string escaped = escape(token);
    std::string command = "C " + std::to_string(seq_++) + " auth_token ";
    command += escaped;
    wipe(escaped);
    pending_.push_back(std::move(command));
}

void Client::link_discord_token_page()
{
    snapshot_.last_error.clear();
    snapshot_.auth_status = "OPEN TOKEN PAGE IN BROWSER";
    snapshot_.qr_width = 0;
    snapshot_.qr_bits.clear();
    snapshot_.auth_url.clear();
    pending_.push_back("C " + std::to_string(seq_++) + " auth_token_page");
}

void Client::cancel_discord_link()
{
    snapshot_.auth_status = "CANCELLING";
    snapshot_.qr_width = 0;
    snapshot_.qr_bits.clear();
    snapshot_.auth_url.clear();
    pending_.push_back("C " + std::to_string(seq_++) + " auth_cancel");
}

void Client::request_guilds()
{
    pending_.push_back("C " + std::to_string(seq_++) + " guilds");
}

void Client::request_channels(const std::string &guild)
{
    pending_.push_back("C " + std::to_string(seq_++) + " channels " + escape(guild));
}

void Client::request_messages(const std::string &channel)
{
    pending_.push_back("C " + std::to_string(seq_++) + " history " + escape(channel));
}

void Client::send_message(const std::string &channel, const std::string &content)
{
    pending_.push_back("C " + std::to_string(seq_++) + " message " + escape(channel) + " " +
                       escape(content));
}
} // namespace yap
