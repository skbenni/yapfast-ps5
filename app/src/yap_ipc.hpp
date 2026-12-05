#pragma once

#include <string>
#include <vector>

namespace yap
{
struct Participant
{
    unsigned long long id = 0;
    std::string name;
    bool muted = false;
    bool deafened = false;
    bool speaking = false;
    int volume = 100;
};

struct Guild
{
    std::string id;
    std::string name;
};

struct Channel
{
    std::string id;
    std::string name;
    bool voice = false;
};

struct ChatMessage
{
    std::string id;
    std::string author;
    std::string timestamp;
    std::string content;
};

struct Snapshot
{
    bool linked = false;
    bool discord_linked = false;
    unsigned qr_width = 0;
    std::string qr_bits;
    std::string auth_url;
    std::string auth_status;
    std::string state = "idle";
    std::string channel_name;
    unsigned long long guild = 0;
    unsigned long long channel = 0;
    unsigned long long since = 0;
    bool muted = false;
    bool deafened = false;
    std::string last_error;
    std::vector<Participant> participants;
    std::vector<Guild> guilds;
    std::vector<Channel> channels;
    std::vector<ChatMessage> messages;
};

class Client
{
  public:
    ~Client();

    void poll();
    Snapshot snapshot() const { return snapshot_; }

    void join_last();
    void join(unsigned long long guild, unsigned long long channel, const std::string &name);
    void leave();
    void set_mute(bool muted);
    void set_deafen(bool deafened);
    void set_volume(unsigned long long user, int volume);
    void link_discord();
    void link_discord_token(const std::string &token);
    void link_discord_token_page();
    void cancel_discord_link();
    void request_guilds();
    void request_channels(const std::string &guild);
    void request_messages(const std::string &channel);
    void send_message(const std::string &channel, const std::string &content);

  private:
    void connect_if_needed();
    void send_line(const std::string &line);
    void pump_commands();
    void pump_receive();
    void handle_line(const std::string &line);
    void disconnect();

    int fd_ = -1;
    unsigned int seq_ = 1;
    unsigned long long last_attempt_ = 0;
    std::string partial_;
    std::vector<std::string> pending_;
    std::vector<Participant> incoming_;
    Snapshot snapshot_;
};
} // namespace yap
