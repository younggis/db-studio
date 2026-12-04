# The fixed WebView2 runtime

Windows Server 2012 R2 has no WebView2 release: Microsoft's supported
operating system list starts at Server 2016. The last series that still runs
on the R2 kernel is 109, so the Windows bundle carries that runtime instead
of asking the target machine to install one.

Fetch it with:

```powershell
pnpm --filter @db-studio/desktop run tauri:webview2
```

The script reads the archive Microsoft publishes and checks its SHA-256, so
the contents of this directory are replaced with the verified runtime rather
than being committed. The `.version` file records which series is in place.

Nothing here is checked in: the runtime is a 180 MB binary that Microsoft
republishes, and pinning it in the repository would only create conflicts.
The directory exists so the build can check it, and so the runtime has a
place to be installed into.
