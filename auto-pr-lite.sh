#!/usr/bin/env bash
# auto-pr-lite.sh — PR otomatis SUPER RINGAN untuk Termux/Android.
#
# Tanpa git, tanpa gh, tanpa jq. Cuma: bash + curl + base64 + GitHub API.
# Tidak clone repo sama sekali (itu yang paling berat di HP).
#
# Pakai:
#   export GH_TOKEN=ghp_xxx          # atau: pkg install gh -y && gh auth login
#   REPO=zomop/as ./auto-pr-lite.sh  # loop tanpa batas (Ctrl+C berhenti)
#   COUNT=10 REPO=zomop/as ./auto-pr-lite.sh
#   DRY_RUN=1 REPO=zomop/as ./auto-pr-lite.sh
#   FILE=LOG.md REPO=zomop/as ./auto-pr-lite.sh
#   RATE_PERCENT=50 MAX_PR_PER_HOUR=30 REPO=zomop/as ./auto-pr-lite.sh
#
# Kenapa ringan & cepat:
#   - Tidak git clone (hemat disk, RAM, dan kuota).
#   - Tidak menjalankan binary gh (gh ~50MB RAM, curl ~5MB).
#   - Tidak jq. Parsing JSON pakai sed (kecil & cepat).
#   - ~4-6 request API per PR, sequential + throttle persen, jadi aman dari rate limit.
#
# UI: gradient, spinner animasi, progress bar, statistik live.
# Konflik otomatis diatasi: branch di-reset ke main terbaru lalu file ditulis ulang.

set -euo pipefail
export LC_ALL=C.UTF-8 2>/dev/null || true
export TERM="${TERM:-xterm-256color}"

API="https://api.github.com"
REPO="${REPO:-${1:-}}"
FILE="${FILE:-AUTO_PR_LOG.md}"
COUNT="${COUNT:-0}"            # 0 = tanpa batas
DRY_RUN="${DRY_RUN:-0}"
SLEEP="${SLEEP:-0.3}"          # jeda antar PR (detik)
RATE_PERCENT="${RATE_PERCENT:-50}"       # pakai maksimal X% kuota GitHub (0 = tanpa batas)
MAX_PR_PER_HOUR="${MAX_PR_PER_HOUR:-30}" # batas PR per jam (0 = tanpa batas)
MIN_GAP_MS="${MIN_GAP_MS:-200}"          # jeda minimal antar request (ms)
BASE_BRANCH="${BASE_BRANCH:-main}"

# ---------- warna (dimatikan kalau output bukan terminal) ----------
if [ -t 1 ]; then
  C0=$'\e[0m'; B=$'\e[1m'; DIM=$'\e[2m'
  RED=$'\e[31m'; GRN=$'\e[32m'; YEL=$'\e[33m'; CYN=$'\e[36m'; MAG=$'\e[35m'; WHT=$'\e[37m'
else
  C0=""; B=""; DIM=""; RED=""; GRN=""; YEL=""; CYN=""; MAG=""; WHT=""
fi

# ---------- token ----------
TOKEN="${GH_TOKEN:-${GITHUB_TOKEN:-}}"
if [ -z "$TOKEN" ] && command -v gh >/dev/null 2>&1; then
  TOKEN="$(gh auth token 2>/dev/null || true)"
fi
if [ -z "$TOKEN" ]; then
  echo "ERROR: token GitHub tidak ditemukan." >&2
  echo "  export GH_TOKEN=ghp_xxx            # cara paling ringan" >&2
  echo "  atau: pkg install gh -y && gh auth login" >&2
  exit 2
fi

# ---------- repo ----------
if [ -z "$REPO" ] && command -v git >/dev/null 2>&1; then
  REPO="$(git remote get-url origin 2>/dev/null | sed -E 's#.*github.com[:/]##; s#\.git$##' || true)"
fi
[ -n "$REPO" ] || { echo "ERROR: set REPO=owner/repo" >&2; exit 2; }
command -v curl >/dev/null 2>&1 || { echo "ERROR: curl belum ada. pkg install curl -y" >&2; exit 2; }

TMP="$(mktemp -d "${TMPDIR:-/tmp}/apr.XXXXXX")"

# cegah dua instance jalan bersamaan (mis. saat bot restart)
LOCKDIR="${TMPDIR:-/tmp}/auto-pr-$(printf '%s' "$REPO" | tr '/' '_').lock"
if ! mkdir "$LOCKDIR" 2>/dev/null; then
  oldpid="$(cat "$LOCKDIR/pid" 2>/dev/null || true)"
  if [ -n "$oldpid" ] && kill -0 "$oldpid" 2>/dev/null; then
    echo "ERROR: auto-pr sudah jalan (pid $oldpid)." >&2
    exit 0
  fi
  rm -rf "$LOCKDIR"
  mkdir "$LOCKDIR" || { echo "ERROR: tidak bisa bikin lock." >&2; exit 1; }
fi
echo $$ > "$LOCKDIR/pid"
trap 'rm -rf "$LOCKDIR" "$TMP"' EXIT

# ---------- util ----------
now_ms() {
  local t
  t="$(date +%s%3N 2>/dev/null)"
  case "$t" in *N*|"") t="$(date +%s)000" ;; esac
  printf '%s' "$t"
}

# baca "key": "value" dari file JSON (cukup untuk respons GitHub)
jstr() { sed -n "s/.*\"$2\": *\"\\([^\"]*\\)\".*/\\1/p" "$1" | head -n 1; }
jnum() { sed -n "s/.*\"$2\": *\([0-9][0-9]*\).*/\1/p" "$1" | head -n 1; }

HTTP_CODE="000"
RL_LIMIT=""; RL_REMAINING=""; RL_RESET=""; RETRY_AFTER=""
LAST_REQ=0

parse_headers() {
  local out
  out="$(awk '
    {
      line = tolower($0)
      if (line ~ /^x-ratelimit-limit:/) { gsub("\r", "", $2); l = $2 }
      else if (line ~ /^x-ratelimit-remaining:/) { gsub("\r", "", $2); r = $2 }
      else if (line ~ /^x-ratelimit-reset:/) { gsub("\r", "", $2); s = $2 }
      else if (line ~ /^retry-after:/) { gsub("\r", "", $2); a = $2 }
    }
    END { print l, r, s, a }
  ' "$TMP/headers" 2>/dev/null)"
  read -r RL_LIMIT RL_REMAINING RL_RESET RETRY_AFTER <<<"$out"
}

throttle() {
  # jaga jeda minimal antar request (secondary rate limit GitHub)
  if [ "$LAST_REQ" -gt 0 ]; then
    local elapsed=$(( $(now_ms) - LAST_REQ ))
    if [ "$elapsed" -lt "$MIN_GAP_MS" ]; then
      local ms=$(( MIN_GAP_MS - elapsed ))
      sleep "0.$(printf '%03d' "$ms")"
    fi
  fi
  # pakai maksimal RATE_PERCENT% dari kuota per jam
  if [ "$RATE_PERCENT" -gt 0 ] && [ -n "$RL_LIMIT" ] && [ -n "$RL_REMAINING" ]; then
    local threshold=$(( RL_LIMIT * (100 - RATE_PERCENT) / 100 ))
    if [ "$RL_REMAINING" -le "$threshold" ]; then
      local wait=$(( RL_RESET - $(date +%s) + 5 ))
      if [ "$wait" -lt 5 ]; then wait=5; fi
      printf '\n  %s⏳ kuota %s/%s ≤ %s%% — tunggu %ss%s\n' "$YEL" "$RL_REMAINING" "$RL_LIMIT" "$RATE_PERCENT" "$wait" "$C0" >&2
      sleep "$wait"
      RL_REMAINING="$RL_LIMIT"
    fi
  fi
  LAST_REQ=$(now_ms)
}

api() { # api METHOD PATH [DATAFILE]  -> body di $TMP/body, kode di $HTTP_CODE
  local method="$1" path="$2" data="${3:-}" attempt=0
  while :; do
    throttle
    local -a args
    args=(-sS -X "$method" "$API$path" -D "$TMP/headers"
      -H "Authorization: Bearer $TOKEN"
      -H "Accept: application/vnd.github+json"
      -H "X-GitHub-Api-Version: 2022-11-28"
      -o "$TMP/body" -w '%{http_code}' --max-time 30)
    if [ -n "$data" ]; then args+=(-H "Content-Type: application/json" -d @"$data"); fi
    HTTP_CODE="$(curl "${args[@]}" 2>"$TMP/err")" || HTTP_CODE="000"
    parse_headers
    if [ "$HTTP_CODE" = 403 ] || [ "$HTTP_CODE" = 429 ]; then
      if [ "$attempt" -lt 3 ]; then
        local w="${RETRY_AFTER:-60}"
        if [ "${RL_REMAINING:-1}" = "0" ] && [ -n "$RL_RESET" ]; then
          w=$(( RL_RESET - $(date +%s) + 5 ))
          if [ "$w" -lt 5 ]; then w=5; fi
        fi
        printf '\n  %s⚠ rate limit (HTTP %s) — tunggu %ss%s\n' "$RED" "$HTTP_CODE" "$w" "$C0" >&2
        sleep "$w"
        attempt=$((attempt + 1))
        continue
      fi
    fi
    break
  done
  if [ "${DEBUG:-0}" = 1 ]; then echo "  API $method $path -> $HTTP_CODE" >&2; fi
  return 0
}

enforce_max_per_hour() {
  [ "$MAX_PR_PER_HOUR" -gt 0 ] || return 0
  local now
  now=$(date +%s)
  if [ $(( now - HOUR_START )) -ge 3600 ]; then HOUR_START=$now; HOUR_COUNT=0; fi
  if [ "$HOUR_COUNT" -ge "$MAX_PR_PER_HOUR" ]; then
    local wait=$(( 3600 - (now - HOUR_START) + 1 ))
    printf '\n  %s⏳ batas %s PR/jam — tunggu %ss%s\n' "$YEL" "$MAX_PR_PER_HOUR" "$wait" "$C0" >&2
    sleep "$wait"
    HOUR_START=$(date +%s); HOUR_COUNT=0
  fi
}

# ---------- UI ----------
SPIN_PID=""
spin_start() {
  printf '\e[s'
  (
    frames=(⠋ ⠙ ⠹ ⠸ ⠼ ⠴ ⠦ ⠧ ⠇ ⠏)
    i=0
    while :; do
      printf '\e[u\e[K  %s%s%s %s%s%s\n' "$CYN" "${frames[i % ${#frames[@]}]}" "$C0" "$WHT" "$1" "$C0"
      sleep 0.08
      i=$((i + 1))
    done
  ) &
  SPIN_PID=$!
}
spin_stop() {
  if [ -n "$SPIN_PID" ]; then
    kill "$SPIN_PID" 2>/dev/null || true
    wait "$SPIN_PID" 2>/dev/null || true
    SPIN_PID=""
  fi
  printf '\e[u\e[K'
}
ok()  { printf '  %s✓%s %s\n' "$GRN" "$C0" "$1"; }
err() { printf '  %s✗%s %s\n' "$RED" "$C0" "$1"; }

gradient() { # teks ASCII per karakter
  local t="$1"
  local i=0 n=${#t}
  local -a pal=(196 202 208 214 220 226 190 154 118 82 46 47 48 49 50 51 45 39 33 27 129 135 141 147 153 159)
  while [ "$i" -lt "$n" ]; do
    printf '\e[1;38;5;%dm%s' "${pal[i % ${#pal[@]}]}" "${t:i:1}"
    i=$((i + 1))
  done
  printf '%s' "$C0"
}

bar() { # bar cur total width
  local cur=$1 total=$2 w=${3:-24} out="" i=0
  local fill=$(( cur * w / total ))
  while [ "$i" -lt "$w" ]; do
    if [ "$i" -lt "$fill" ]; then out="${out}█"; else out="${out}░"; fi
    i=$((i + 1))
  done
  printf '%s%s%s' "$GRN" "$out" "$C0"
}

LOG1=""; LOG2=""; LOG3=""
draw() {
  printf '\e[H\e[J'
  printf '  '; gradient "AUTO-PR LITE"; printf '\n'
  printf '  %s%s%s\n' "$CYN" "──────────────────────────────────────────────" "$C0"
  printf '  %sRepo%s    %s\n' "$CYN" "$C0" "$REPO"
  printf '  %sTarget%s  %s @ %s\n' "$CYN" "$C0" "$FILE" "$BASE_BRANCH"
  printf '  %sMode%s    %s\n' "$CYN" "$C0" "$([ "$COUNT" = 0 ] && echo '∞ tanpa batas' || echo "$COUNT PR")"
  if [ -n "$RL_LIMIT" ] && [ -n "$RL_REMAINING" ]; then
    local used=$(( RL_LIMIT - RL_REMAINING ))
    printf '  %sGitHub%s   %s/%s (%s%% terpakai) · ambang %s%%\n' "$CYN" "$C0" "$RL_REMAINING" "$RL_LIMIT" "$(( used * 100 / RL_LIMIT ))" "$RATE_PERCENT"
  else
    printf '  %sGitHub%s   kuota belum diketahui\n' "$CYN" "$C0"
  fi
  printf '  %sBatas%s    %s PR/jam\n' "$CYN" "$C0" "$([ "$MAX_PR_PER_HOUR" = 0 ] && echo '∞' || echo "$MAX_PR_PER_HOUR")"
  printf '  %s%s%s\n' "$CYN" "──────────────────────────────────────────────" "$C0"
  printf '  %sTerakhir%s\n' "$MAG" "$C0"
  printf '    %s\n' "${LOG1:-${DIM}(belum ada)${C0}}"
  printf '    %s\n' "${LOG2:- }"
  printf '    %s\n' "${LOG3:- }"
  printf '  %s%s%s\n' "$CYN" "──────────────────────────────────────────────" "$C0"
  local el=$(( ($(now_ms) - START) / 1000 )) rate=0
  if [ "$el" -gt 0 ]; then rate=$(( i * 60 / el )); fi
  printf '  %sTotal%s    %s PR · %s%s%s merged · %s%s%s gagal\n' \
    "$CYN" "$C0" "$i" "$GRN" "$MERGED" "$C0" "$RED" "$FAILED" "$C0"
  printf '  %sSpeed%s    %s PR/menit\n' "$CYN" "$C0" "$rate"
  if [ "$COUNT" != 0 ]; then
    printf '  %s %s%d%%%s\n' "$(bar "$i" "$COUNT" 24)" "$GRN" "$(( i * 100 / COUNT ))" "$C0"
  else
    printf '  %s∞%s\n' "$GRN" "$C0"
  fi
  printf '  %s%s%s\n' "$CYN" "──────────────────────────────────────────────" "$C0"
}

# ---------- langkah API ----------
fetch_file() { # -> BLOB_SHA, OLD (dari main / cache)
  BLOB_SHA=""; OLD=""
  if [ "$CACHE_OK" = 1 ]; then
    BLOB_SHA="$CACHED_BLOB"; OLD="$CACHED_OLD"; return 0
  fi
  api GET "/repos/$REPO/contents/$FILE?ref=$BASE_BRANCH"
  [ "$HTTP_CODE" = 200 ] || return 0
  BLOB_SHA="$(jstr "$TMP/body" sha)"
  local b64
  b64="$(jstr "$TMP/body" content | sed 's/\\n//g; s/\\\//\//g')"
  OLD="$(printf '%s' "$b64" | base64 -d 2>/dev/null || true)"
}

build_content() { # -> NEW, B64NEW, N (nomor urut global dari isi file)
  OLD="${OLD%$'\n'}"
  local n=0
  if [ -n "$OLD" ]; then
    n="$(printf '%s\n' "$OLD" | grep -c '^- Update #' || true)"
  fi
  N=$((n + 1))
  LINE="- Update #$N — $(date -u +%Y-%m-%dT%H:%M:%SZ)"
  if [ -n "$OLD" ]; then
    NEW="$(printf '%s\n%s' "$OLD" "$LINE")"$'\n'
  else
    NEW="# Auto PR Log

$LINE"$'\n'
  fi
  B64NEW="$(printf '%s' "$NEW" | base64 | tr -d '\n')"
}

put_file() {
  if [ -n "$BLOB_SHA" ]; then
    printf '{"message":"auto: update #%s","content":"%s","branch":"%s","sha":"%s"}' \
      "$i" "$B64NEW" "$BRANCH" "$BLOB_SHA" > "$TMP/data"
  else
    printf '{"message":"auto: update #%s","content":"%s","branch":"%s"}' \
      "$i" "$B64NEW" "$BRANCH" > "$TMP/data"
  fi
  api PUT "/repos/$REPO/contents/$FILE" "$TMP/data"
  # kalau cache basi (blob sha tidak cocok), ambil ulang lalu coba lagi
  if { [ "$HTTP_CODE" = 409 ] || [ "$HTTP_CODE" = 422 ]; } && [ "$CACHE_OK" = 1 ]; then
    CACHE_OK=0
    fetch_file
    build_content
    api PUT "/repos/$REPO/contents/$FILE" "$TMP/data"
  fi
  if [ "$HTTP_CODE" = 200 ] || [ "$HTTP_CODE" = 201 ]; then
    CACHED_BLOB="$(jstr "$TMP/body" sha)"
    CACHED_OLD="$NEW"
    CACHE_OK=1
  fi
}

create_branch() { # $1 = sha main
  printf '{"ref":"refs/heads/%s","sha":"%s"}' "$BRANCH" "$1" > "$TMP/data"
  api POST "/repos/$REPO/git/refs" "$TMP/data"
}

move_branch() { # $1 = sha main terbaru (force, PR tetap terbuka)
  printf '{"sha":"%s","force":true}' "$1" > "$TMP/data"
  api PATCH "/repos/$REPO/git/refs/heads/$BRANCH" "$TMP/data"
}

delete_branch() { api DELETE "/repos/$REPO/git/refs/heads/$BRANCH"; }

# hapus branch di background (tidak memblokir iterasi berikutnya)
delete_branch_async() {
  curl -sS -X DELETE "$API/repos/$REPO/git/refs/heads/$BRANCH" \
    -H "Authorization: Bearer $TOKEN" \
    -H "Accept: application/vnd.github+json" \
    -H "X-GitHub-Api-Version: 2022-11-28" \
    -o /dev/null >/dev/null 2>&1 &
}

# cache isi file: setelah PR merged, main berisi file buatan kita,
# jadi iterasi berikutnya tidak perlu GET ulang (hemat 1 request).
CACHE_OK=0; CACHED_BLOB=""; CACHED_OLD=""; CACHED_MAIN=""

# ---------- mulai ----------
START=$(now_ms)
i=0; MERGED=0; FAILED=0; N=1
HOUR_START=$(date +%s); HOUR_COUNT=0

while :; do
  i=$((i + 1))
  if [ "$COUNT" != 0 ] && [ "$i" -gt "$COUNT" ]; then break; fi
  T0=$(now_ms)
  BRANCH="auto/pr-$i-$(date +%s)-$$"
  enforce_max_per_hour
  draw

  # 1) ambil main terbaru (pakai cache dari merge sebelumnya kalau ada)
  if [ -n "$CACHED_MAIN" ]; then
    MAIN_SHA="$CACHED_MAIN"
  else
    spin_start "Ambil $BASE_BRANCH terbaru..."
    api GET "/repos/$REPO/git/ref/heads/$BASE_BRANCH"
    spin_stop
    MAIN_SHA="$(jstr "$TMP/body" sha)"
    if [ "$HTTP_CODE" != 200 ] || [ -z "$MAIN_SHA" ]; then
      err "Gagal ambil $BASE_BRANCH (HTTP $HTTP_CODE)"
      FAILED=$((FAILED + 1)); LOG3="$LOG2"; LOG2="$LOG1"; LOG1="Update #$N ✗ gagal ambil main"
      sleep "$SLEEP"; continue
    fi
  fi

  if [ "$DRY_RUN" = 1 ]; then
    fetch_file
    build_content
    ok "DRY-RUN #$i siap: $LINE"
    CACHE_OK=1; CACHED_BLOB="$BLOB_SHA"; CACHED_OLD="$NEW"
    LOG3="$LOG2"; LOG2="$LOG1"; LOG1="Update #$N · dry-run"
    sleep "$SLEEP"; continue
  fi

  # 2) buat branch dari main terbaru
  spin_start "Buat branch $BRANCH..."
  create_branch "$MAIN_SHA"
  if [ "$HTTP_CODE" != 201 ]; then move_branch "$MAIN_SHA"; fi
  spin_stop

  # 3) baca file lama + susun isi baru
  spin_start "Baca & susun $FILE..."
  fetch_file
  build_content
  spin_stop

  # 4) commit ke branch
  spin_start "Tulis perubahan ke branch..."
  put_file
  spin_stop
  if [ "$HTTP_CODE" != 200 ] && [ "$HTTP_CODE" != 201 ]; then
    err "Gagal commit (HTTP $HTTP_CODE)"
    FAILED=$((FAILED + 1)); LOG3="$LOG2"; LOG2="$LOG1"; LOG1="Update #$N ✗ gagal commit"
    sleep "$SLEEP"; continue
  fi

  # 5) buat PR
  spin_start "Buat PR..."
  printf '{"title":"auto: update #%s","body":"PR otomatis update #%s — dibuat %s UTC.","head":"%s","base":"%s"}' \
    "$N" "$N" "$(date -u '+%Y-%m-%d %H:%M:%S')" "$BRANCH" "$BASE_BRANCH" > "$TMP/data"
  api POST "/repos/$REPO/pulls" "$TMP/data"
  spin_stop
  PR_NUM=""
  if [ "$HTTP_CODE" = 201 ]; then PR_NUM="$(jnum "$TMP/body" number)"; fi
  if [ -z "$PR_NUM" ]; then
    err "Gagal buat PR (HTTP $HTTP_CODE)"
    FAILED=$((FAILED + 1)); LOG3="$LOG2"; LOG2="$LOG1"; LOG1="Update #$N ✗ gagal buat PR"
    sleep "$SLEEP"; continue
  fi

  # 6) merge + auto solve konflik (maks 3x)
  merged=0
  for try in 1 2 3; do
    spin_start "Merge PR #$PR_NUM (percobaan $try/3)..."
    printf '{"merge_method":"merge"}' > "$TMP/data"
    api PUT "/repos/$REPO/pulls/$PR_NUM/merge" "$TMP/data"
    spin_stop
    if [ "$HTTP_CODE" = 200 ]; then merged=1; CACHED_MAIN="$(jstr "$TMP/body" sha)"; break; fi

    # Konflik / branch kedaluwarsa: pindahkan branch ke main TERBARU,
    # lalu tulis ulang file kita di atasnya. PR tetap terbuka.
    api GET "/repos/$REPO/git/ref/heads/$BASE_BRANCH"
    MAIN2="$(jstr "$TMP/body" sha)"
    if [ -n "$MAIN2" ]; then CACHED_MAIN="$MAIN2"; fi
    if [ -n "$MAIN2" ]; then move_branch "$MAIN2"; fi
    fetch_file
    build_content
    put_file
    sleep 1
  done

  # 7) hapus branch (background, tidak menunggu)
  delete_branch_async

  if [ "$merged" = 1 ]; then
    MERGED=$((MERGED + 1))
    HOUR_COUNT=$((HOUR_COUNT + 1))
    LOG3="$LOG2"; LOG2="$LOG1"
    LOG1="Update #$N  ✓ merged  $(( ($(now_ms) - T0) / 100 )).$(( ($(now_ms) - T0) % 100 / 10 ))s"
    ok "PR #$i merged"
  else
    FAILED=$((FAILED + 1))
    LOG3="$LOG2"; LOG2="$LOG1"
    LOG1="Update #$N  ✗ gagal merge"
    err "PR #$i gagal merge (HTTP $HTTP_CODE)"
  fi
  sleep "$SLEEP"
done

# ---------- ringkasan ----------
wait 2>/dev/null || true
printf '\e[H\e[J'
printf '  '; gradient "AUTO-PR LITE"; printf '\n'
printf '  %s%s%s\n' "$CYN" "──────────────────────────────────────────────" "$C0"
printf '  %sSelesai%s  %s PR · %s%s%s merged · %s%s%s gagal\n' \
  "$B" "$C0" "$(( i > 0 ? i - 1 : 0 ))" "$GRN" "$MERGED" "$C0" "$RED" "$FAILED" "$C0"
printf '  %sRepo%s     %s\n' "$CYN" "$C0" "$REPO"
printf '  %s%s%s\n' "$CYN" "──────────────────────────────────────────────" "$C0"
