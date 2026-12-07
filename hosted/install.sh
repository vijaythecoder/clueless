#!/bin/bash
# Sets up, or updates, the Clueless meeting bot on this Mac, so the Clueless app can join
# meetings by link. Run it again after pulling new code to update. See SELF_HOSTING.md.
#
#   hosted/install.sh           set up or update
#   hosted/install.sh --check   only check what this Mac still needs
set -euo pipefail

REPO="$(cd "$(dirname "$0")/.." && pwd)"
BOT="$HOME/Library/Application Support/Clueless Meeting Bot"
AGENTS="$HOME/Library/LaunchAgents"
LOGS="$HOME/Library/Logs"
SERVICE=com.clueless.meeting-bot
TUNNEL_AGENT=com.clueless.meeting-bot-tunnel
TUNNEL_NAME=clueless-meeting-bot
TUNNEL_CONFIG="$HOME/.cloudflared/clueless-meeting-bot.yml"
DATABASE=clueless_meeting_bot
LOCAL=http://127.0.0.1:8102
DOMAIN="gui/$(id -u)"

say() { printf '\n==> %s\n' "$*"; }
fail() {
    printf '\nStopped: %s\n' "$*" >&2
    exit 1
}

case "${1:-}" in
    "" | --check) ;;
    -h | --help)
        sed -n '2,6p' "$0" | sed 's/^# \{0,1\}//'
        exit 0
        ;;
    *) fail "unknown option $1. Use --check or no option." ;;
esac

# Tools can be installed but missing from PATH in a fresh shell.
[ -x /opt/homebrew/bin/brew ] && eval "$(/opt/homebrew/bin/brew shellenv)"
[ -x /usr/local/bin/brew ] && eval "$(/usr/local/bin/brew shellenv)"
[ -d "$HOME/.cargo/bin" ] && PATH="$HOME/.cargo/bin:$PATH"
# Homebrew keeps versioned Postgres off PATH. Add the newest one unless all three tools
# this script uses are already there.
postgres_tools() { command -v pg_isready >/dev/null && command -v psql >/dev/null && command -v createdb >/dev/null; }
if ! postgres_tools && command -v brew >/dev/null; then
    newest=$(ls -d "$(brew --prefix)"/opt/postgresql@*/bin 2>/dev/null | sort -t @ -k 2 -n -r | head -n 1)
    [ -z "$newest" ] || PATH="$newest:$PATH"
fi

# --- What this Mac needs ---------------------------------------------------------------

missing=0
check() { # label, yes/no, how to get it
    if [ "$2" = yes ]; then
        printf '  ok       %s\n' "$1"
    else
        printf '  missing  %s: %s\n' "$1" "$3"
        missing=1
    fi
}
has() { command -v "$1" >/dev/null && echo yes || echo no; }

rust_ok=no
if command -v cargo >/dev/null; then
    version=$(cargo --version | awk '{print $2}')
    major=${version%%.*}
    minor=${version#*.}
    minor=${minor%%.*}
    if [ "$major" -gt 1 ] || [ "$minor" -ge 99 ]; then rust_ok=yes; fi
fi
postgres_up=no
command -v pg_isready >/dev/null && pg_isready -q -h 127.0.0.1 -p 5432 && postgres_up=yes

say "Checking this Mac"
check "macOS" "$([ "$(uname)" = Darwin ] && echo yes || echo no)" "the meeting bot setup is for macOS"
check "Xcode Command Line Tools" "$(xcode-select -p >/dev/null 2>&1 && echo yes || echo no)" "xcode-select --install"
check "Homebrew" "$(has brew)" "install it from https://brew.sh"
check "Rust 1.99 or newer" "$rust_ok" "install from https://rustup.rs, or run: rustup update stable"
check "Postgres" "$(postgres_tools && echo yes || echo no)" "brew install postgresql@18"
check "Postgres running" "$postgres_up" "brew services start postgresql@18"
check "cloudflared" "$(has cloudflared)" "brew install cloudflared"

cat <<'EOF'

You'll also need:
  - A Recall.ai account: its API key, its region (such as us-west-2) and its webhook
    signing secret (starts with whsec_). Recall charges for bot time.
  - A domain in your Cloudflare account, for a hostname such as bot.example.com.
  - This Mac on and awake during meetings the bot joins.
EOF

if [ "$missing" = 1 ]; then
    fail "install what's missing above, then run this again."
fi
if [ "${1:-}" = --check ]; then
    printf '\nThis Mac has everything. Run hosted/install.sh to set it up.\n'
    exit 0
fi

# --- Settings ---------------------------------------------------------------------------

saved() { # key -> value from an existing env file
    [ -f "$BOT/env" ] || return 0
    sed -n "s/^$1=//p" "$BOT/env" | tail -n 1 | sed -e "s/^'//" -e "s/'\$//"
}
ask() { # prompt, pattern, error -> answer
    local answer
    while true; do
        read -r -p "$1: " answer || fail "no answer given."
        if [[ "$answer" =~ $2 ]]; then
            printf '%s' "$answer"
            return
        fi
        printf '%s\n' "$3" >&2
    done
}
ask_secret() { # prompt, pattern, error -> answer, not shown while typed
    local answer
    while true; do
        read -r -s -p "$1: " answer || fail "no answer given."
        printf '\n' >&2
        if [[ "$answer" =~ $2 ]]; then
            printf '%s' "$answer"
            return
        fi
        printf '%s\n' "$3" >&2
    done
}

say "Settings"
printf "Don't run this during a meeting: it restarts the meeting bot.\n"
mkdir -p "$BOT" "$AGENTS" "$LOGS"

webhook=$(saved HOSTED_RECALL_WEBHOOK_URL)
if [ -n "$webhook" ]; then
    host=${webhook#https://}
    host=${host%%/*}
    printf 'Using the hostname saved before: %s\n' "$host"
else
    host=$(ask "Hostname for Recall's webhooks, on a domain in your Cloudflare account (such as bot.example.com)" \
        '^[A-Za-z0-9]([A-Za-z0-9-]*[A-Za-z0-9])?(\.[A-Za-z0-9]([A-Za-z0-9-]*[A-Za-z0-9])?)+$' \
        "Enter a hostname only, such as bot.example.com, without https://")
    webhook="https://$host/webhooks/recall"
fi

region=$(saved HOSTED_RECALL_REGION)
[ -n "$region" ] || region=$(ask "Recall region (us-west-2, us-east-1, eu-central-1 or ap-northeast-1)" \
    '^[a-z0-9-]+$' "Enter the region as it appears in your Recall dashboard address, such as us-west-2")

key=$(saved HOSTED_RECALL_API_KEY)
[ -n "$key" ] || key=$(ask_secret "Recall API key (not shown as you type)" \
    "^[A-Za-z0-9_.-]+\$" "That doesn't look like a Recall API key. Paste it again.")

secret=$(saved HOSTED_RECALL_SECRET)
[ -n "$secret" ] || secret=$(ask_secret "Recall webhook signing secret, starting with whsec_ (not shown)" \
    "^whsec_[A-Za-z0-9+/=]+\$" "The signing secret starts with whsec_. Paste it again.")

database=$(saved HOSTED_DATABASE_URL)
if [ -z "$database" ]; then
    role=$(ask "Postgres user (press Enter for $USER, Homebrew's default)" '^[A-Za-z0-9_]*$' \
        "Enter a Postgres user name, such as postgres")
    role=${role:-$USER}
    found=$(psql -h 127.0.0.1 -U "$role" -d postgres -tAc \
        "SELECT 1 FROM pg_database WHERE datname = '$DATABASE'") ||
        fail "couldn't connect to Postgres on 127.0.0.1:5432 as $role. Check that Postgres is
running and that the user exists, then run this again."
    if [ "$found" != 1 ]; then
        say "Creating the $DATABASE database"
        createdb -h 127.0.0.1 -U "$role" "$DATABASE"
    fi
    database="postgres://$role@127.0.0.1:5432/$DATABASE"
fi

token=$(saved HOSTED_CONTROL_TOKEN)
[ -n "$token" ] || token=$(openssl rand -base64 48 | tr '+/' '-_' | tr -d '=\n')

# Add only what's missing, so a re-run never replaces settings you changed by hand.
umask 077
touch "$BOT/env"
chmod 600 "$BOT/env"
[ ! -s "$BOT/env" ] || [ -z "$(tail -c 1 "$BOT/env")" ] || printf '\n' >>"$BOT/env"
add() { [ -n "$(saved "$1")" ] || printf "%s='%s'\n" "$1" "$2" >>"$BOT/env"; }
add HOSTED_DATABASE_URL "$database"
add HOSTED_RECALL_API_KEY "$key"
add HOSTED_RECALL_SECRET "$secret"
add HOSTED_RECALL_REGION "$region"
add HOSTED_CONTROL_TOKEN "$token"
add HOSTED_APP_URL "$LOCAL"
add HOSTED_RECALL_WEBHOOK_URL "$webhook"
umask 022

# --- Build and run the service ----------------------------------------------------------

say "Building the meeting bot (the first build takes a few minutes)"
cargo build --release --locked --manifest-path "$REPO/hosted/Cargo.toml" --target-dir "$REPO/hosted/target"
# Copy, then rename, so a running copy is never overwritten in place.
cp "$REPO/hosted/target/release/clueless-hosted" "$BOT/meeting-bot.new"
mv -f "$BOT/meeting-bot.new" "$BOT/meeting-bot"

cat >"$BOT/run.sh" <<'EOF'
#!/bin/sh
# Starts the Clueless meeting bot service with the settings in ./env.
cd "$(dirname "$0")" || exit 1
set -a
. ./env
set +a
exec ./meeting-bot "$@"
EOF
chmod 755 "$BOT/run.sh"

say "Updating the database"
"$BOT/run.sh" migrate --force

agent() { # label, program arguments... -> writes and (re)loads a LaunchAgent
    local label=$1 plist="$AGENTS/$1.plist" arg
    shift
    {
        cat <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>$label</string>
    <key>ProgramArguments</key>
    <array>
EOF
        for arg in "$@"; do printf '        <string>%s</string>\n' "$arg"; done
        cat <<EOF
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
    <string>$LOGS/$label.out.log</string>
    <key>StandardErrorPath</key>
    <string>$LOGS/$label.err.log</string>
</dict>
</plist>
EOF
    } >"$plist"
    plutil -lint -s "$plist"
    launchctl bootout "$DOMAIN/$label" 2>/dev/null || true
    for _ in 1 2 3 4 5 6 7 8 9 10; do
        launchctl bootstrap "$DOMAIN" "$plist" 2>/dev/null && return
        sleep 1
    done
    launchctl bootstrap "$DOMAIN" "$plist"
}

say "Starting the meeting bot"
agent "$SERVICE" "$BOT/run.sh" serve --host 127.0.0.1 --port 8102
for _ in $(seq 1 30); do
    curl -fs -o /dev/null "$LOCAL/up" && break
    sleep 1
done
curl -fs -o /dev/null "$LOCAL/up" ||
    fail "the meeting bot didn't start. See $LOGS/$SERVICE.err.log"
reply=$(printf 'header = "Authorization: Bearer %s"\n' "$token" | curl -fs -K - "$LOCAL/connection" || true)
case "$reply" in
    *clueless-meeting-bot*) ;;
    *) fail "the meeting bot started but didn't accept its control token. Check $BOT/env" ;;
esac

# --- Public address for Recall ----------------------------------------------------------

public() { curl -s -o /dev/null -m 10 -w '%{http_code}' -X POST "$webhook" || true; }

if [ "$(public)" = 401 ]; then
    say "Recall can already reach $webhook"
else
    say "Connecting $host to this Mac with a Cloudflare Tunnel"
    if [ ! -f "$HOME/.cloudflared/cert.pem" ]; then
        printf 'Cloudflare opens in your browser. Sign in and pick the domain %s is on.\n' "$host"
        cloudflared tunnel login
    fi
    tunnel_id() {
        cloudflared tunnel list -o json -n "$TUNNEL_NAME" 2>/dev/null |
            plutil -extract 0.id raw -o - - 2>/dev/null || true
    }
    id=$(tunnel_id)
    if [ -z "$id" ]; then
        cloudflared tunnel create "$TUNNEL_NAME"
        id=$(tunnel_id)
    fi
    [ -n "$id" ] || fail "couldn't find the $TUNNEL_NAME tunnel in Cloudflare."
    [ -f "$HOME/.cloudflared/$id.json" ] ||
        fail "the $TUNNEL_NAME tunnel exists but its credentials aren't on this Mac. Delete it with
  cloudflared tunnel delete $TUNNEL_NAME
and run this again."
    cloudflared tunnel route dns "$TUNNEL_NAME" "$host" ||
        fail "couldn't point $host at the tunnel. This happens when $host already points at
something else in Cloudflare. Use another hostname, or remove that record if nothing else
uses it, then run this again."

    cat >"$TUNNEL_CONFIG" <<EOF
# Forwards only Recall's webhooks to the Clueless meeting bot. Written by hosted/install.sh.
tunnel: $id
credentials-file: $HOME/.cloudflared/$id.json

ingress:
  - hostname: $host
    path: ^/webhooks/recall\$
    service: $LOCAL
    originRequest:
      httpHostHeader: 127.0.0.1:8102
  - service: http_status:404
EOF
    cloudflared tunnel --config "$TUNNEL_CONFIG" ingress validate
    agent "$TUNNEL_AGENT" "$(command -v cloudflared)" --config "$TUNNEL_CONFIG" tunnel run "$id"

    printf 'Waiting for %s to reach this Mac' "$webhook"
    reached=no
    for _ in $(seq 1 18); do
        if [ "$(public)" = 401 ]; then
            reached=yes
            break
        fi
        printf '.'
        sleep 5
    done
    printf '\n'
    if [ "$reached" = no ]; then
        printf 'Not reachable yet. New DNS records can take a few minutes. Check later with:\n'
        printf '  curl -s -o /dev/null -w "%%{http_code}\\n" -X POST %s\n' "$webhook"
        printf 'It prints 401 once Recall can reach the meeting bot.\n'
    fi
fi

# --- Done -------------------------------------------------------------------------------

printf '%s' "$token" | pbcopy
cat <<EOF

The meeting bot is running.

In Clueless, open Settings › Connections › Joining meetings by link and enter:
  Service address: $LOCAL
  Access token:    paste it, it's on your clipboard

To copy the token again:
  sed -n "s/^HOSTED_CONTROL_TOKEN=//p" "$BOT/env" | tr -d "'" | pbcopy

Optional: in the Recall dashboard, add a webhook for bot status changes at
  $webhook
so Clueless learns right away when a bot leaves a meeting.
EOF
