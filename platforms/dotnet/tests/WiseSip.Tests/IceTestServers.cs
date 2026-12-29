using System.Buffers.Binary;
using System.Collections.Concurrent;
using System.Net;
using System.Net.Sockets;
using System.Security.Cryptography;
using System.Text;

namespace WiseSip.Tests;

/// <summary>A UDP socket on the loopback interface; what the answer function makes of a packet goes back to its sender.</summary>
internal class UdpServer : IDisposable
{
    private readonly UdpClient _socket = new(new IPEndPoint(IPAddress.Loopback, 0));

    public UdpServer(Func<byte[], byte[]?> answer)
    {
        Port = ((IPEndPoint)_socket.Client.LocalEndPoint!).Port;
        _ = Task.Run(async () =>
        {
            try
            {
                while (true)
                {
                    UdpReceiveResult packet = await _socket.ReceiveAsync();
                    if (answer(packet.Buffer) is { } reply) await _socket.SendAsync(reply, packet.RemoteEndPoint);
                }
            }
            catch (Exception e) when (e is ObjectDisposedException or SocketException)
            {
                // closed
            }
        });
    }

    public int Port { get; }

    public void Dispose() => _socket.Dispose();
}

/// <summary>What a STUN or TURN server was asked: the method, and the user of a request that had the right password.</summary>
internal sealed record Asked(string Method, string? User);

/// <summary>
/// A STUN and TURN server that looks whether the password of a request is the one it was made with. It relays nothing; when it
/// grants, whoever has the right password gets the address <see cref="Relayed"/>, else it refuses all the same.
/// </summary>
internal sealed class TurnServer : UdpServer
{
    /// <summary>Nothing is there.</summary>
    public const string Relayed = "192.0.2.77 50000";

    private const string Realm = "test";

    private TurnServer(string password, bool grants, ConcurrentQueue<Asked> asked) : base(packet => Answer(packet, password, grants, asked)) => Requests = asked;

    public TurnServer(string password, bool grants = false) : this(password, grants, new ConcurrentQueue<Asked>())
    {
    }

    public ConcurrentQueue<Asked> Requests { get; }

    /// <summary>The users that asked for an address with the right password; null stands for a wrong one.</summary>
    public IReadOnlyList<string?> Users => Requests.Where(a => a.Method == "allocate").Select(a => a.User).Distinct().ToList();

    private static byte[] Attribute(int type, byte[] value)
    {
        var bytes = new byte[4 + (value.Length + 3) / 4 * 4];
        BinaryPrimitives.WriteUInt16BigEndian(bytes, (ushort)type);
        BinaryPrimitives.WriteUInt16BigEndian(bytes.AsSpan(2), (ushort)value.Length);
        value.CopyTo(bytes, 4);
        return bytes;
    }

    /// <summary>An IPv4 address as the XOR- attributes have it.</summary>
    private static byte[] Hidden(byte[] address, int port)
    {
        byte[] cookie = [0x21, 0x12, 0xA4, 0x42];
        return [0, 1, (byte)((port >> 8) ^ 0x21), (byte)((port & 0xFF) ^ 0x12), .. address.Zip(cookie, (a, b) => (byte)(a ^ b))];
    }

    /// <summary>RFC 8489 14.5: over all of the message before the attribute, with a length that ends behind it.</summary>
    private static byte[] Signature(byte[] message, string user, string password)
    {
        byte[] key = MD5.HashData(Encoding.UTF8.GetBytes($"{user}:{Realm}:{password}"));
        var signed = (byte[])message.Clone();
        BinaryPrimitives.WriteUInt16BigEndian(signed.AsSpan(2), (ushort)(signed.Length + 24 - 20));
        return HMACSHA1.HashData(key, signed);
    }

    private static byte[] Message(int type, byte[] request, byte[] body)
    {
        var bytes = new byte[20 + body.Length];
        BinaryPrimitives.WriteUInt16BigEndian(bytes, (ushort)type);
        BinaryPrimitives.WriteUInt16BigEndian(bytes.AsSpan(2), (ushort)body.Length);
        request.AsSpan(4, 16).CopyTo(bytes.AsSpan(4));
        body.CopyTo(bytes, 20);
        return bytes;
    }

    private static byte[]? Answer(byte[] packet, string password, bool grants, ConcurrentQueue<Asked> asked)
    {
        int type = BinaryPrimitives.ReadUInt16BigEndian(packet);
        if (type == 0x0001) asked.Enqueue(new Asked("binding", null));
        if (type != 0x0003) return null;
        string user = "";
        for (int at = 20; at + 4 <= packet.Length;)
        {
            int kind = BinaryPrimitives.ReadUInt16BigEndian(packet.AsSpan(at)), length = BinaryPrimitives.ReadUInt16BigEndian(packet.AsSpan(at + 2));
            byte[] value = packet[(at + 4)..(at + 4 + length)];
            if (kind == 0x0006) user = Encoding.UTF8.GetString(value);
            if (kind == 0x0008)
            {
                bool right = Signature(packet[..at], user, password).SequenceEqual(value);
                asked.Enqueue(new Asked("allocate", right ? user : null));
                return right && grants ? Grant(packet, user, password) : Refusal(packet, 403);
            }
            at += 4 + (length + 3) / 4 * 4;
        }
        return Refusal(packet, 401);
    }

    /// <summary>The relayed address, the caller's own (made up) and the lifetime.</summary>
    private static byte[] Grant(byte[] request, string user, string password)
    {
        byte[] body = [.. Attribute(0x0016, Hidden([192, 0, 2, 77], 50_000)), .. Attribute(0x0020, Hidden([198, 51, 100, 7], 40_000)), .. Attribute(0x000D, [0, 0, 2, 0x58])];
        return Message(0x0103, request, [.. body, .. Attribute(0x0008, Signature(Message(0x0103, request, body), user, password))]);
    }

    private static byte[] Refusal(byte[] request, int code) => Message(0x0113, request,
        [.. Attribute(0x0009, [0, 0, (byte)(code / 100), (byte)(code % 100)]), .. Attribute(0x0014, Encoding.UTF8.GetBytes(Realm)), .. Attribute(0x0015, "nonce"u8.ToArray())]);
}

/// <summary>The SIP server of one phone: it registers the phone and answers its calls with an SDP, or refuses them with 486.</summary>
internal sealed class SipServer : UdpServer
{
    private SipServer(string? answer, ConcurrentQueue<string> offers, ConcurrentQueue<string> contacts)
        : base(packet => Reply(Encoding.UTF8.GetString(packet), answer, offers, contacts)) => (Offers, Contacts) = (offers, contacts);

    public SipServer(string? answer = null) : this(answer, new ConcurrentQueue<string>(), new ConcurrentQueue<string>())
    {
    }

    /// <summary>The call description of every INVITE.</summary>
    public ConcurrentQueue<string> Offers { get; }

    /// <summary>The Contact of every REGISTER.</summary>
    public ConcurrentQueue<string> Contacts { get; }

    /// <summary>The answer of a far end with ICE and one address, <c>127.0.0.1:port</c>.</summary>
    public static string AnswerWithIce(int port) => string.Concat(new[]
    {
        "v=0", "o=- 1 1 IN IP4 127.0.0.1", "s=-", "c=IN IP4 127.0.0.1", "t=0 0", "a=ice-ufrag:farr", "a=ice-pwd:farawayfarawayfaraway1234",
        $"m=audio {port} RTP/AVP 0", "a=rtcp-mux", "a=sendrecv", $"a=candidate:1 1 UDP 2130706431 127.0.0.1 {port} typ host",
    }.Select(line => line + "\r\n"));

    private static byte[]? Reply(string request, string? answer, ConcurrentQueue<string> offers, ConcurrentQueue<string> contacts)
    {
        string[] parts = request.Split("\r\n\r\n", 2);
        string[] lines = parts[0].Split("\r\n");
        string method = lines[0].Split(' ')[0];
        if (method is "ACK" or "SIP/2.0" or "") return null;
        IEnumerable<string> Of(string name) => lines.Where(l => l.StartsWith(name + ":", StringComparison.OrdinalIgnoreCase));
        if (method == "REGISTER") contacts.Enqueue(Of("Contact").First());
        string status = "200 OK", body = "";
        if (method == "INVITE")
        {
            offers.Enqueue(parts[1]);
            if (answer is null) status = "486 Busy Here";
            else body = answer;
        }
        var head = new List<string> { $"SIP/2.0 {status}" };
        head.AddRange(Of("Via"));
        head.AddRange(Of("From"));
        head.AddRange(Of("To").Select(to => to.Contains(";tag=") ? to : to + ";tag=far"));
        head.AddRange(Of("Call-ID"));
        head.AddRange(Of("CSeq"));
        head.Add("Expires: 600");
        if (method == "INVITE") head.Add($"Contact: <{lines[0].Split(' ')[1]}>");
        else head.AddRange(Of("Contact"));
        if (body.Length > 0) head.Add("Content-Type: application/sdp");
        head.Add($"Content-Length: {body.Length}");
        return Encoding.UTF8.GetBytes(string.Join("\r\n", head) + "\r\n\r\n" + body);
    }
}
