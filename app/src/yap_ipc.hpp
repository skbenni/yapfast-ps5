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

struct Snapshot
{
    bool linked = false;
    std::string state = "idle";
    std::string channel_name;
    unsigned long long guild = 0;
    unsigned long long channel = 0;
    unsigned long long since = 0;
    bool muted = false;
    bool deafened = false;
    std::string last_error;
    std::vector<Participant> participants;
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

  private:
    void connect_if_needed();
    void launch_daemon();
    void send_line(const std::string &line);
    void pump_commands();
    void pump_receive();
    void handle_line(const std::string &line);
    void disconnect();

    int fd_ = -1;
    unsigned int seq_ = 1;
    unsigned long long last_attempt_ = 0;
    unsigned long long last_launch_ = 0;
    std::string partial_;
    std::vector<std::string> pending_;
    std::vector<Participant> incoming_;
    Snapshot snapshot_;
};
} // namespace yap
