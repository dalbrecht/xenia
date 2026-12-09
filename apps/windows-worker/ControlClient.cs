using System.IO;
using System.Net.Sockets;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;

namespace XeniaWorker;

/// Talks to a running `xenia worker` over its local control channel. On Windows that is a
/// loopback TCP port and a random secret, both in `control.json` in the worker home
/// (`%USERPROFILE%\.xenia-worker`); a request without the secret is refused. One JSON line
/// each way. The worker may be this app's own engine or the background service.
public static class ControlClient
{
    public sealed class Failure : Exception
    {
        public bool NotRunning { get; }
        public Failure(string message, bool notRunning) : base(message) { NotRunning = notRunning; }
    }

    public static string Home()
    {
        var home = Environment.GetEnvironmentVariable("XENIA_WORKER_HOME");
        if (!string.IsNullOrEmpty(home)) return home;
        var profile = Environment.GetEnvironmentVariable("HOME");
        if (string.IsNullOrEmpty(profile)) profile = Environment.GetFolderPath(Environment.SpecialFolder.UserProfile);
        return Path.Combine(profile, ".xenia-worker");
    }

    public static string Endpoint()
    {
        var path = Environment.GetEnvironmentVariable("XENIA_CONTROL_SOCKET");
        return string.IsNullOrEmpty(path) ? Path.Combine(Home(), "control.json") : path;
    }

    /// Sends one command and returns the worker's reply. Blocking; call it off the UI thread.
    public static JsonObject Request(string command, IReadOnlyDictionary<string, string>? fields = null, string? endpoint = null)
    {
        endpoint ??= Endpoint();
        JsonObject saved;
        try
        {
            saved = JsonNode.Parse(File.ReadAllText(endpoint)) as JsonObject ?? throw new Failure("control.json is not readable.", true);
        }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException or JsonException)
        {
            throw new Failure("No worker is running on this PC.", true);
        }
        var port = saved["port"]?.GetValue<int>() ?? 0;
        var secret = saved["secret"]?.GetValue<string>() ?? "";
        if (port <= 0 || port > 65535) throw new Failure("control.json has no port.", true);
        var request = new JsonObject { ["command"] = command, ["secret"] = secret };
        if (fields is not null) foreach (var (key, value) in fields) request[key] = value;
        using var client = new TcpClient();
        try
        {
            if (!client.ConnectAsync("127.0.0.1", port).Wait(TimeSpan.FromSeconds(3))) throw new Failure("No worker is running on this PC.", true);
        }
        catch (AggregateException)
        {
            // Why: a stale control.json from a worker that has stopped points at a closed port.
            throw new Failure("No worker is running on this PC.", true);
        }
        client.ReceiveTimeout = 10_000;
        client.SendTimeout = 5_000;
        using var stream = client.GetStream();
        var line = Encoding.UTF8.GetBytes(request.ToJsonString() + "\n");
        stream.Write(line, 0, line.Length);
        using var reader = new StreamReader(stream, Encoding.UTF8);
        var answer = reader.ReadLine() ?? throw new Failure("The worker sent no answer.", false);
        var reply = JsonNode.Parse(answer) as JsonObject ?? throw new Failure("The worker sent no answer.", false);
        if (reply["ok"]?.GetValue<bool>() == false)
            throw new Failure(reply["error"]?.GetValue<string>() ?? "The worker refused.", false);
        return reply;
    }
}
