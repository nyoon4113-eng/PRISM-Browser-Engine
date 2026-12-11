# Security and video DRM

PRISM treats every website as untrusted, so it splits into separate programs with different powers, and the parts that run website code have almost none.

![process model · 3 kinds of process](images/fig-12.png)

*process model · 3 kinds of process*

**Layers of protection**

| Layer | What it does |
| --- | --- |
| Rust | Prevents most memory bugs, the kind behind many browser attacks; unsafe code is kept to a few small, reviewed places |
| Sandbox | Each site's content process runs in a Windows AppContainer with no file, network or registry access of its own |
| Site isolation | Different sites never share a process, which protects against CPU attacks like Spectre |
| Web rules | Same-origin rules, HTTPS by default, certificate checks with `rustls`, safe downloads through Windows SmartScreen |
| JavaScript | No JIT on untrusted sites at first, memory limits per site, third-party scripts quarantined |
| Testing | `cargo-fuzz` throws millions of broken pages and scripts at the engine to find crashes before attackers do |

Early PRISM builds are for testing, not for banking, until these layers have been tested for a long time.

### Video DRM: PlayReady, built into Windows

Netflix, Disney+ and Prime Video need DRM to play. PRISM uses Microsoft PlayReady, which ships inside Windows, instead of waiting on Google's Widevine licence, which small browsers have waited months for ([Samuel Maddock](https://blog.samuelmaddock.com/posts/the-end-of-indie-web-browsers/)).

1. **Build the web side:** the media and encrypted-media standards in PRISM, connected to Windows' Media Foundation, which Microsoft recommends to browsers on Windows ([Microsoft Learn](<https://learn.microsoft.com/en-us/previous-versions/windows/apps/dn466732(v=win.10)>)). Firefox took this route in version 111 ([Mozilla](https://bugzilla.mozilla.org/show_bug.cgi?id=1810817)), and Chrome 140 and later accepts PlayReady on Windows 11 ([Fora Soft](https://www.forasoft.com/learn/video-streaming/articles-streaming/playready-deep-dive)).
2. **Confirm licence terms with Microsoft.** Microsoft requires a licence from developers who build their own PlayReady client ([Microsoft Learn](https://learn.microsoft.com/cs-cz/playready/overview/license-to-use-playready)); whether a browser that only calls Windows' built-in component needs one must be confirmed before launch.
3. **Test** with Microsoft's PlayReady test server.
4. **Ask the streaming services** to accept PRISM once playback works.
5. **Apply for Widevine as a backup.**
