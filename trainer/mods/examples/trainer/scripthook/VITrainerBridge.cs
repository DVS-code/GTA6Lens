using System;
using System.Diagnostics;
using System.Globalization;
using GTA;

// A read-only bridge. The managed tick calls the game through Script Hook VI.
// The installer loads this script from the host's scripts directory.
public sealed class VITrainerBridge : Script
{
    private const string StatusVariable = "VITRAINER_SHVI_SNAPSHOT";
    private long nextSample;

    public VITrainerBridge()
    {
        Interval = 0;
        Tick += PublishStatus;
        Environment.SetEnvironmentVariable(StatusVariable, null);
        Log.Write("VITrainer bridge started");
    }

    private void PublishStatus(object? sender, EventArgs args)
    {
        long stamp = Stopwatch.GetTimestamp();
        if (stamp < nextSample)
            return;

        nextSample = stamp + Stopwatch.Frequency;
        uint frame = unchecked((uint)Game.FrameCount);
        uint gameMilliseconds = unchecked((uint)Game.GameTime);
        if (frame == 0 && gameMilliseconds == 0)
            return;

        // Stopwatch and VITrainer use the same Windows performance counter.
        long milliseconds = stamp / Stopwatch.Frequency * 1000
            + stamp % Stopwatch.Frequency * 1000 / Stopwatch.Frequency;
        string status = string.Create(CultureInfo.InvariantCulture,
            $"{milliseconds},{frame},{gameMilliseconds}");
        Environment.SetEnvironmentVariable(StatusVariable, status);
    }
}
