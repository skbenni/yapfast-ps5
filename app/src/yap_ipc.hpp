#pragma once

#include <cstdint>
#include <map>
#include <memory>
#include <set>
#include <string>
#include <vector>

#include "yap_gfx.hpp"

namespace yap
{
constexpr int kProtocolVersion = 2;

struct Participant
{
    unsigned long long id = 0;
    std::string name;
    bool muted = false;
    bool deafened = false;
    bool speaking = false;
    int volume = 100;
};

struct Me
{
    std::string id;
    std::string name;
    std::string username;
    std::string avatar;
    std::string status = "online";
};

struct Guild
{
    std::string id;
    std::string name;
    std::string icon;
    bool unread = false;
    int mentions = 0;
};

enum class ChannelKind
{
    Text,
    Voice,
    News,
    Stage,
    Forum,
    Category
};

struct Channel
{
    std::string id;
    std::string name;
    ChannelKind kind = ChannelKind::Text;
    std::string parent;
    bool unread = false;
    int mentions = 0;
    std::string topic;
    bool voice() const { return kind == ChannelKind::Voice || kind == ChannelKind::Stage; }
};

struct VoiceMember
{
    std::string channel;
    std::string user_id;
    std::string name;
    std::string avatar;
    bool muted = false;
    bool deafened = false;
    bool streaming = false;
};

struct DirectMessage
{
    std::string id;
    std::string name;
    std::string user_id;
    std::string avatar;
    std::string status;
    bool unread = false;
    int mentions = 0;
    bool group = false;
};

enum class FriendKind
{
    Friend,
    Incoming,
    Outgoing,
    Blocked
};

struct Friend
{
    std::string user_id;
    std::string name;
    std::string username;
    std::string avatar;
    FriendKind kind = FriendKind::Friend;
    std::string status;
};

struct Reaction
{
    std::string emoji;
    int count = 0;
    bool me = false;
};

struct ChatMessage
{
    std::string id;
    std::string author_id;
    std::string author;
    std::string avatar;
    std::string timestamp;
    std::string content;
    bool edited = false;
    bool mine = false;
    bool pinned = false;
    bool system = false;
    bool mentions_me = false;
    std::string reply_author;
    std::string reply_text;
    std::vector<std::string> attachments;
    std::vector<Reaction> reactions;
};

struct Typing
{
    std::string user_id;
    std::string name;
    unsigned long long until = 0;
};

struct Toast
{
    std::string title;
    std::string body;
    std::string channel;
};

struct State
{
    bool linked = false;          // connected to the daemon
    bool outdated = false;        // the daemon refused this app's protocol
    std::string daemon_version;
    bool discord_linked = false;
    std::string gateway = "offline"; // offline, connecting, ready
    Me me;
    unsigned qr_width = 0;
    std::string qr_bits;
    std::string auth_url;
    std::string auth_status;
    std::vector<std::string> auth_log; // the daemon's login trace, newest last

    std::string call_state = "idle";
    std::string call_channel_name;
    unsigned long long call_guild = 0;
    unsigned long long call_channel = 0;
    unsigned long long call_since = 0;
    bool muted = false;
    bool deafened = false;
    std::vector<Participant> participants;
    std::string voice_engine; // "discord" when calls carry sound; "mock" while they are only simulated
    int mic = 0;              // 0 not checked yet, 1 ready, 2 none found

    std::string last_error;
    std::vector<Guild> guilds;
    bool guilds_loaded = false;
    std::vector<DirectMessage> dms;
    bool dms_loaded = false;
    std::vector<Friend> friends;
    bool friends_loaded = false;
    std::string channels_guild;
    std::vector<Channel> channels;
    bool channels_loading = false;
    std::vector<VoiceMember> voice_members;

    std::string messages_channel;
    std::vector<ChatMessage> messages;
    bool messages_loading = false;
    bool messages_more = false;   // older history exists
    bool older_loading = false;
    unsigned long long messages_revision = 0;

    std::string pins_channel;
    std::vector<ChatMessage> pins;
    bool pins_loading = false;

    std::map<std::string, std::vector<Typing>> typing;
    std::vector<Toast> toasts;
    std::string open_channel; // a DM the daemon opened for the app to show
};

class Client
{
  public:
    ~Client();

    void poll();
    const State &state() const { return state_; }
    State &mutable_state() { return state_; }

    // Voice
    void join_last();
    void join(unsigned long long guild, unsigned long long channel, const std::string &name);
    void leave();
    void set_mute(bool muted);
    void set_deafen(bool deafened);
    void set_volume(unsigned long long user, int volume);

    // Login
    void link_discord();
    void link_discord_token(const std::string &token);
    void link_discord_token_page();
    void link_discord_password(const std::string &login, const std::string &password);
    void send_discord_mfa(const std::string &code);
    void cancel_discord_link();
    void logout();

    // Text
    void request_guilds();
    void request_dms();
    void request_friends();
    void request_channels(const std::string &guild);
    void request_messages(const std::string &channel);
    void request_older(const std::string &channel, const std::string &before);
    void request_pins(const std::string &channel);
    void send_message(const std::string &channel, const std::string &content, const std::string &reply_to = {});
    void edit_message(const std::string &channel, const std::string &message, const std::string &content);
    void delete_message(const std::string &channel, const std::string &message);
    void react(const std::string &channel, const std::string &message, const std::string &emoji, bool add);
    void typing(const std::string &channel);
    void ack(const std::string &channel, const std::string &message);
    void open_dm(const std::string &user);
    void set_status(const std::string &status);
    void focus(const std::string &guild, const std::string &channel);
    void accept_friend(const std::string &user, bool accept);

    // Pictures: guild icons and user avatars, fetched once and kept.
    gfx::ImageRef image(const std::string &kind, const std::string &id, const std::string &hash);

  private:
    void queue(const std::string &verb, const std::vector<std::string> &args = {});
    void connect_if_needed();
    void send_line(const std::string &line);
    void pump_commands();
    void pump_receive();
    void handle_line(const std::string &line);
    void handle_event(const std::vector<std::string> &tokens);
    void disconnect();

    int fd_ = -1;
    unsigned int seq_ = 1;
    unsigned int hello_seq_ = 0;
    unsigned long long last_attempt_ = 0;
    std::string partial_;
    std::vector<std::string> pending_;
    std::vector<Participant> incoming_;
    std::vector<ChatMessage> incoming_messages_;
    bool incoming_older_ = false;
    std::string incoming_channel_;
    std::vector<Channel> incoming_channels_;
    std::vector<VoiceMember> incoming_voice_;
    std::vector<Guild> incoming_guilds_;
    std::vector<DirectMessage> incoming_dms_;
    std::vector<Friend> incoming_friends_;
    std::vector<ChatMessage> incoming_pins_;
    std::map<std::string, gfx::ImageRef> images_;
    std::set<std::string> requested_images_;
    State state_;

    friend class FakeDaemon;
};

ChatMessage parse_message(const std::vector<std::string> &tokens, std::size_t first);
} // namespace yap
