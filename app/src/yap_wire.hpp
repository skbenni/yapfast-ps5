#pragma once

// Line protocol helpers shared by the IPC client and the host preview.

#include <algorithm>
#include <cstdlib>
#include <string>
#include <vector>

namespace yap::wire
{
inline int hex_value(char digit)
{
    if (digit >= '0' && digit <= '9')
        return digit - '0';
    if (digit >= 'a' && digit <= 'f')
        return digit - 'a' + 10;
    if (digit >= 'A' && digit <= 'F')
        return digit - 'A' + 10;
    return -1;
}

// Splits on every space; empty arguments stay in place.
inline std::vector<std::string> split(const std::string &line)
{
    return [&] {
        std::vector<std::string> tokens(1);
        for (char character : line)
        {
            if (character == ' ')
                tokens.emplace_back();
            else if (character != '\r' && character != '\n')
                tokens.back().push_back(character);
        }
        return tokens;
    }();
}

inline std::vector<std::string> split_on(const std::string &value, char separator)
{
    std::vector<std::string> parts;
    if (value.empty())
        return parts;
    parts.emplace_back();
    for (char character : value)
    {
        if (character == separator)
            parts.emplace_back();
        else
            parts.back().push_back(character);
    }
    return parts;
}

inline std::string unescape(const std::string &value)
{
    std::string out;
    out.reserve(value.size());
    for (std::size_t index = 0; index < value.size(); ++index)
    {
        if (value[index] == '%' && index + 2 < value.size())
        {
            const int high = hex_value(value[index + 1]);
            const int low = hex_value(value[index + 2]);
            if (high >= 0 && low >= 0)
            {
                out.push_back(static_cast<char>(high * 16 + low));
                index += 2;
                continue;
            }
        }
        out.push_back(value[index]);
    }
    return out;
}

inline std::string escape(const std::string &value)
{
    static const char *digits = "0123456789ABCDEF";
    std::string out;
    out.reserve(value.size());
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

inline void wipe(std::string &value)
{
    std::fill(value.begin(), value.end(), '\0');
    value.clear();
}
} // namespace yap::wire
