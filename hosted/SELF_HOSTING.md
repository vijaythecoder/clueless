# Run your own meeting bot

This guide is for developers who want Clueless to join meetings by link without Clueless Cloud. You run the meeting bot service on your own Mac, with your own Recall.ai account, and Clueless talks to it over `127.0.0.1`.

If you'd rather not run a service, use **Listen to this Mac** in the app. It's free, needs only your OpenAI key, and doesn't require anything in this guide. Joining by link without setup is planned as part of Clueless Cloud.

There are three ways to set it up:

1. [Let Claude or ChatGPT walk you through it](#set-it-up-with-claude-or-chatgpt). It explains what you need first and runs the install script with you.
2. [Run the install script yourself](#set-it-up-with-the-install-script).
3. [Do every step by hand](#set-it-up-by-hand).

## How it fits together

```
Clueless app ──(control token)──▶ meeting bot service on 127.0.0.1:8102 ──▶ Recall.ai bot API
                                          ▲
Recall.ai ──(signed transcript webhooks)──┘ through a Cloudflare Tunnel (https://bot.example.com/webhooks/recall)
```

- The app asks the service to send a bot to a meeting link, then reads the transcript from it.
- Recall sends each finished line to the service as a signed webhook. Recall has to reach your Mac, so you need a public HTTPS address. A Cloudflare Tunnel provides one without opening a port on your router.
- The tunnel forwards only `/webhooks/recall`. The control routes stay on `127.0.0.1` and are never reachable from the internet.
- Your Mac has to be on and awake, with the service and tunnel running, during any meeting the bot joins.

## What you need

- A Mac with Xcode Command Line Tools (`xcode-select --install`) and [Homebrew](https://brew.sh).
- Rust 1.99 or newer (`rustup update stable`).
- Postgres. These steps use Homebrew's.
- A [Recall.ai](https://www.recall.ai) account. Recall charges for bot time, so check their pricing first.
- A Cloudflare account with a domain on it, for the public webhook address. Any other HTTPS tunnel works if it can forward one path and set the `Host` header (see [step 6](#6-give-recall-a-public-address)).
- `cloudflared`: `brew install cloudflared`.

Throughout this guide, `bot.example.com` stands for a hostname on your own domain. Replace it everywhere.

## Set it up with Claude or ChatGPT

Copy this prompt into Claude, ChatGPT or another assistant. An assistant that can run commands on your Mac, such as Claude Code or Codex, can do the steps with you. A chat-only assistant gives you one command at a time.

```text
Help me set up "joining meetings by link" for Clueless, the open-source meeting coach for Mac. The repository is https://github.com/vijaythecoder/clueless and the setup guide is https://github.com/vijaythecoder/clueless/blob/main/hosted/SELF_HOSTING.md. Read the guide before you start.

1. Before anything else, explain in plain words what this setup is and what it needs, then go through the requirements with me one at a time and wait for my answer to each:
   - A Mac that is on and awake during every meeting the bot joins.
   - Being comfortable running commands in Terminal.
   - Xcode Command Line Tools, Homebrew, Rust 1.99 or newer, Postgres and cloudflared. You'll help me install any I'm missing.
   - A Recall.ai account. Recall sends the bot into meetings and charges for bot time, so I should check their pricing before I start.
   - A Cloudflare account with a domain I can add a hostname to, such as bot.mydomain.com. Recall has to reach my Mac over HTTPS, and a Cloudflare Tunnel does that without opening ports on my router.
   - About 30 to 60 minutes.
2. If I'm missing something I don't want to get, such as a domain or a Recall account, or this sounds like more than I want to take on, stop and tell me my other options: Clueless Cloud, the paid hosted option where joining by link needs no setup (the guide says whether it's available yet), or "Listen to this Mac", which is free, built into the app, and needs only an OpenAI API key. Don't push me to self-host.
3. If I want to go ahead, guide me one step at a time: clone the repository, run hosted/install.sh --check, help me install whatever it reports as missing, then run hosted/install.sh and help me answer its questions. Use the manual steps in the guide only if the script fails.
4. Never ask me to paste my Recall API key, Recall signing secret or Clueless control token into this conversation. I'll type them into the install script myself, and it hides them as I type.
5. If you can run commands on my Mac, show me each command and say what it does before you run it, and let me run hosted/install.sh myself because it asks for secrets. If you can't run commands, give me one command at a time and wait for me to paste back the output.
6. When it's done, help me connect Clueless in Settings › Connections › Joining meetings by link, and test it by pasting a meeting link on Home.
```

## Set it up with the install script

First check what your Mac still needs. This changes nothing:

```sh
git clone https://github.com/vijaythecoder/clueless.git
cd clueless
hosted/install.sh --check
```

Install anything it lists as missing, then run:

```sh
hosted/install.sh
```

It asks for your hostname, Recall region, Recall API key, Recall signing secret and Postgres user, and hides the key and secret as you type them. Then it:

- creates the database,
- builds the service and installs it with its settings in `~/Library/Application Support/Clueless Meeting Bot/`,
- starts it in the background,
- signs you in to Cloudflare in your browser if needed, creates the tunnel and points your hostname at it,
- checks that Recall can reach it,
- and copies the control token to your clipboard for Clueless.

The script never replaces a setting that's already in `env`. To use a Postgres URL with a password or on another host, put `HOSTED_DATABASE_URL` in `env` before you run it. To update after pulling new code, run `hosted/install.sh` again: it reuses your settings, rebuilds, and restarts the service. Don't run it during a meeting.

Then [connect Clueless](#8-connect-clueless).

## Set it up by hand

The install script does steps 1 to 6 for you. Follow them yourself if you'd rather see each piece, or if the script fails.

### 1. Create the database

```sh
brew install postgresql@18
brew services start postgresql@18
"$(brew --prefix postgresql@18)/bin/createdb" -h 127.0.0.1 clueless_meeting_bot
```

The database URL is then `postgres://YOUR_MAC_USERNAME@127.0.0.1:5432/clueless_meeting_bot`. Homebrew's Postgres trusts local connections, so no password is needed. Homebrew doesn't put versioned Postgres commands on your `PATH`, which is why `createdb` is called by its full path. If yours requires one, add it as `postgres://user:password@…`.

### 2. Collect your Recall details

From the Recall dashboard, note:

- **API key.**
- **Region** of your workspace, such as `us-west-2`, `us-east-1`, `eu-central-1` or `ap-northeast-1`. It's in the dashboard URL (`https://us-west-2.recall.ai/…`).
- **Webhook signing secret.** It starts with `whsec_`. The service rejects any webhook that isn't signed with it.

### 3. Make a control token

The app uses this token to start and stop bots. Anyone holding it can run bots on your Recall account and read their transcripts, so keep it private and never put it in a build or a commit.

```sh
openssl rand -base64 48 | tr '+/' '-_' | tr -d '='
```

It must be URL-safe and between 32 and 512 characters. The command above prints 64.

### 4. Build and install the service

From the repository root:

```sh
cargo build --release --locked --manifest-path hosted/Cargo.toml

BOT="$HOME/Library/Application Support/Clueless Meeting Bot"
mkdir -p "$BOT"
cp hosted/target/release/clueless-hosted "$BOT/meeting-bot"

cat > "$BOT/run.sh" <<'EOF'
#!/bin/sh
# Starts the Clueless meeting bot service with the settings in ./env.
cd "$(dirname "$0")" || exit 1
set -a
. ./env
set +a
exec ./meeting-bot "$@"
EOF
chmod 755 "$BOT/run.sh"
```

Create the settings file and make it readable only by you:

```sh
touch "$BOT/env" && chmod 600 "$BOT/env"
open -e "$BOT/env"
```

Put this in it, with your own values:

```sh
HOSTED_DATABASE_URL=postgres://YOUR_MAC_USERNAME@127.0.0.1:5432/clueless_meeting_bot
HOSTED_RECALL_API_KEY=your-recall-api-key
HOSTED_RECALL_SECRET=whsec_your-signing-secret
HOSTED_RECALL_REGION=us-west-2
HOSTED_CONTROL_TOKEN=the-token-from-step-3
HOSTED_APP_URL=http://127.0.0.1:8102
HOSTED_RECALL_WEBHOOK_URL=https://bot.example.com/webhooks/recall
```

- `HOSTED_APP_URL` must be `http://127.0.0.1:8102`. The service only answers requests addressed to that host.
- `HOSTED_RECALL_WEBHOOK_URL` must use `https` and end with exactly `/webhooks/recall`, with no query string. The service gives this address to every bot it creates.

Then create the tables:

```sh
"$BOT/run.sh" migrate --force
```

### 5. Run it in the background

A LaunchAgent starts the service when you log in and restarts it if it stops.

```sh
BOT="$HOME/Library/Application Support/Clueless Meeting Bot"
cat > ~/Library/LaunchAgents/com.clueless.meeting-bot.plist <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>com.clueless.meeting-bot</string>
    <key>ProgramArguments</key>
    <array>
        <string>$BOT/run.sh</string>
        <string>serve</string>
        <string>--host</string>
        <string>127.0.0.1</string>
        <string>--port</string>
        <string>8102</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <dict>
        <key>SuccessfulExit</key>
        <false/>
    </dict>
    <key>ThrottleInterval</key>
    <integer>5</integer>
    <key>StandardOutPath</key>
    <string>$HOME/Library/Logs/com.clueless.meeting-bot.out.log</string>
    <key>StandardErrorPath</key>
    <string>$HOME/Library/Logs/com.clueless.meeting-bot.err.log</string>
</dict>
</plist>
EOF
launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/com.clueless.meeting-bot.plist
```

Check that it answers:

```sh
curl -s http://127.0.0.1:8102/up
```

If it doesn't, the reason is usually in `~/Library/Logs/com.clueless.meeting-bot.err.log`. A message starting with `Invalid or missing prototype configuration` names the setting to fix in `env`.

### 6. Give Recall a public address

Create a named Cloudflare Tunnel and point your hostname at it:

```sh
cloudflared tunnel login
cloudflared tunnel create clueless-meeting-bot
cloudflared tunnel route dns clueless-meeting-bot bot.example.com
```

`tunnel create` prints the tunnel's ID and writes its credentials to `~/.cloudflared/TUNNEL_ID.json`. Create `~/.cloudflared/clueless-meeting-bot.yml`:

```yaml
tunnel: TUNNEL_ID
credentials-file: /Users/YOUR_MAC_USERNAME/.cloudflared/TUNNEL_ID.json

ingress:
  - hostname: bot.example.com
    path: ^/webhooks/recall$
    service: http://127.0.0.1:8102
    originRequest:
      httpHostHeader: 127.0.0.1:8102
  - service: http_status:404
```

- `path` lets only the webhook through. Everything else gets a 404 from Cloudflare.
- `httpHostHeader` is required. Without it the service sees `bot.example.com` as the host and turns the request away.

Run the tunnel in the background with a second LaunchAgent:

```sh
cat > ~/Library/LaunchAgents/com.clueless.meeting-bot-tunnel.plist <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>com.clueless.meeting-bot-tunnel</string>
    <key>ProgramArguments</key>
    <array>
        <string>$(brew --prefix)/bin/cloudflared</string>
        <string>--config</string>
        <string>$HOME/.cloudflared/clueless-meeting-bot.yml</string>
        <string>tunnel</string>
        <string>run</string>
        <string>clueless-meeting-bot</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <dict>
        <key>SuccessfulExit</key>
        <false/>
    </dict>
    <key>ThrottleInterval</key>
    <integer>5</integer>
    <key>StandardOutPath</key>
    <string>$HOME/Library/Logs/com.clueless.meeting-bot-tunnel.out.log</string>
    <key>StandardErrorPath</key>
    <string>$HOME/Library/Logs/com.clueless.meeting-bot-tunnel.err.log</string>
</dict>
</plist>
EOF
launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/com.clueless.meeting-bot-tunnel.plist
```

Check the route from outside. An unsigned request should be refused by the service, not by Cloudflare:

```sh
curl -s -o /dev/null -w '%{http_code}\n' -X POST https://bot.example.com/webhooks/recall
```

A `4xx` code other than `404` (usually `401`) means the request reached the service. `404` means the tunnel's `path` or `hostname` doesn't match. `502` or `530` means the tunnel is up but can't reach the service.

### 7. Bot status updates (optional)

In the Recall dashboard, add a webhook endpoint for bot status changes with the same address, `https://bot.example.com/webhooks/recall`. Clueless then learns right away when a bot leaves or fails. Without it, the service checks bot status with the Recall API instead, which is slower.

### 8. Connect Clueless

First confirm the token works:

```sh
curl -s -H "Authorization: Bearer YOUR_CONTROL_TOKEN" http://127.0.0.1:8102/connection
```

It should print `{"service":"clueless-meeting-bot"}`.

In Clueless, open **Settings › Connections › Joining meetings by link** and enter:

- **Service address:** `http://127.0.0.1:8102`
- **Access token:** your control token

Clueless checks them against the service and saves them in macOS Keychain. Paste a Zoom, Google Meet, Teams, Webex or GoTo link on Home and press **Start listening**. The bot asks to join, so admit it from the meeting's waiting room if it has one.

## Updating

After pulling new code, run `hosted/install.sh` again. To update by hand:

```sh
cargo build --release --locked --manifest-path hosted/Cargo.toml
cp hosted/target/release/clueless-hosted "$HOME/Library/Application Support/Clueless Meeting Bot/meeting-bot"
"$HOME/Library/Application Support/Clueless Meeting Bot/run.sh" migrate --force
launchctl kickstart -k gui/$(id -u)/com.clueless.meeting-bot
```

Don't update during a meeting: lines that arrive while the service restarts may be lost.

## Stopping or removing it

```sh
launchctl bootout gui/$(id -u)/com.clueless.meeting-bot
launchctl bootout gui/$(id -u)/com.clueless.meeting-bot-tunnel
```

To remove it entirely, also delete the two plists in `~/Library/LaunchAgents`, the `Clueless Meeting Bot` folder in `~/Library/Application Support`, the tunnel (`cloudflared tunnel delete clueless-meeting-bot`) and its DNS record, and the database (`dropdb clueless_meeting_bot`).

## Troubleshooting

| Symptom | Likely cause |
| --- | --- |
| "Couldn't reach the meeting service at that address" | The service isn't running. Check `launchctl print gui/$(id -u)/com.clueless.meeting-bot` and the error log. |
| "The meeting service didn't accept that token" | The token in Settings doesn't match `HOSTED_CONTROL_TOKEN`. Restart the service after changing `env`. |
| "That address isn't a meeting service that's set up for joining by link" | The service is running without `HOSTED_RECALL_API_KEY`, `HOSTED_RECALL_REGION` and `HOSTED_CONTROL_TOKEN`, so joining by link is off. Add all three to `env` and restart it. |
| The bot joins but no lines appear | Recall can't reach the webhook. Run the check at the end of step 6, and confirm `HOSTED_RECALL_WEBHOOK_URL` matches your hostname. |
| Webhooks arrive but are rejected | `HOSTED_RECALL_SECRET` isn't the signing secret from your Recall workspace. |
| The bot never joins | Check the Recall dashboard for the bot's status. Meetings with a waiting room need someone to admit it. |
| The same link won't start a second bot | The previous bot for that link hasn't fully left yet. Stop it from Clueless or wait for it to finish. |

## Security notes

- Keep `env` at mode 600. It holds your Recall key and the control token.
- Expose only `/webhooks/recall`. Every other route stays on `127.0.0.1`.
- Never put the control token in an app build, a commit, or a shared config. The app stores it in Keychain.
- Meeting links and their passwords go to Recall when a bot is created and aren't saved in the database. Transcript lines are saved in your Postgres database.
