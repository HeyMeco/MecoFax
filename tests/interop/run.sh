#!/usr/bin/env bash
# Interop test: MecoFax <-> Asterisk/spandsp (res_fax_spandsp) over SIP, G.711 and T.38.
# Usage: tests/interop/run.sh /path/to/linux/mecofax-binary
# Requires the image "mecofax-interop-asterisk" (see Dockerfile.asterisk).
set -euo pipefail
BIN=${1:?path to linux mecofax binary}
HERE=$(cd "$(dirname "$0")" && pwd)
WORK=$(mktemp -d "$HERE/../../target/interop.XXXX")
NET=mfx-interop
cleanup() { docker rm -f mfx-ast mfx-app >/dev/null 2>&1 || true; docker network rm $NET >/dev/null 2>&1 || true; }
[ -n "${KEEP:-}" ] || trap cleanup EXIT
cleanup
docker network create $NET >/dev/null

docker run -d --name mfx-ast --network $NET -e AST_ECM="${AST_ECM:-yes}" -v "$HERE/asterisk:/cfg:ro" mecofax-interop-asterisk \
  sh -c 'cp /cfg/* /etc/asterisk/ && sed -i "s/^ecm=.*/ecm=$AST_ECM/" /etc/asterisk/res_fax.conf && convert -size 1728x2200 xc:white -font /usr/share/fonts/dejavu/DejaVuSans.ttf -fill black -pointsize 56 \
    -annotate +120+260 "Interop-Test von Asterisk/spandsp" -pointsize 36 \
    -annotate +120+400 "Zeile 2: The quick brown fox jumps over the lazy dog 0123456789" \
    -draw "rectangle 120,600 1600,640" -draw "circle 860,1200 860,1500" \
    -density 204x196 -units PixelsPerInch -monochrome -compress Group4 /fax/out/test.tif; exec asterisk -f -vvv' >/dev/null

mkdir -p "$WORK/data"
cat > "$WORK/data/mecofax.toml" <<EOF
listen = "0.0.0.0:8080"
data_dir = "/data"
admin_password = "interop"
log = "info,rsipstack=warn,mecofax_t30=debug"
[general]
station_name = "MecoFax Interop"
station_id = "+49 30 5550100"
[sip]
bind = "0.0.0.0:5060"
rtp_port_min = 40000
rtp_port_max = 40050
[[sip.accounts]]
id = "ast"
name = "Asterisk"
registrar = "mfx-ast"
username = "mecofax"
password = "secret"
register = true
t38 = "initiate"
[[sip.accounts.numbers]]
number = "201"
default_send = true
[[sip.accounts]]
id = "ast2"
name = "Asterisk G.711"
registrar = "mfx-ast"
username = "mecofax2"
password = "secret"
register = true
t38 = "off"
[[sip.accounts.numbers]]
number = "202"
EOF
cp "$BIN" "$WORK/mecofax"
sleep 3
docker run -d --name mfx-app --network $NET ${APP_ENV:-} -p 8099:8080 -v "$WORK:/w" -v "$WORK/data:/data" \
  debian:bookworm-slim /w/mecofax --config /data/mecofax.toml >/dev/null

API=http://127.0.0.1:8099/api/v1
for i in $(seq 1 30); do [ "$(curl -sf $API/sip/status 2>/dev/null | grep -o '"registered"' | wc -l)" -ge 2 ] && break; sleep 1; done
if [ -n "${DEBUG:-}" ]; then docker exec mfx-ast asterisk -rx "fax set debug on" >/dev/null; docker exec mfx-ast asterisk -rx "pjsip set logger on" >/dev/null; fi
echo "== registration: $(curl -s $API/sip/status)"

numid() { curl -s $API/numbers | python3 -c "import json,sys;print([n['id'] for n in json.load(sys.stdin) if n['number']=='$1'][0])"; }
send() { # $1 = destination, $2 = sender number
  local up draft from
  up=$(curl -s -H 'X-MecoFax: 1' -F "file=@$HERE/sample.txt" $API/uploads | python3 -c 'import json,sys;print(json.load(sys.stdin)[0]["id"])')
  from=$(numid $2)
  draft=$(curl -s -H 'Content-Type: application/json' -d "{\"from_number_id\":\"$from\",\"recipients\":[{\"number\":\"$1\"}],\"subject\":\"Interop $1\",\"cover\":{\"enabled\":true,\"message\":\"spandsp interop\"},\"items\":[{\"upload_id\":\"$up\",\"source_page\":0,\"rotation\":\"0\"}]}" $API/drafts | python3 -c 'import json,sys;print(json.load(sys.stdin)["id"])')
  curl -s -X POST -H 'X-MecoFax: 1' $API/drafts/$draft/send | python3 -c 'import json,sys;print(json.load(sys.stdin)["jobs"][0]["id"])'
}
wait_job() {
  for i in $(seq 1 90); do
    s=$(curl -s $API/jobs/$1 | python3 -c 'import json,sys;j=json.load(sys.stdin);a=j["attempts"][-1] if j["attempts"] else {};print(j["status"],a.get("result"),a.get("info"),a.get("detail"))')
    case "$s" in sent*|failed*|retry_wait*) echo "$s"; return;; esac; sleep 2
  done; echo "timeout"
}
wait_rx() { # $1 = expected inbox count
  for i in $(seq 1 90); do
    n=$(curl -s $API/faxes | python3 -c 'import json,sys;print(json.load(sys.stdin)["total"])')
    [ "$n" -ge "$1" ] && { curl -s $API/faxes | python3 -c 'import json,sys;f=json.load(sys.stdin)["items"][0];print(f["status"],f["pages"],f["info"],f["failure"])'; return; }
    sleep 2
  done; echo "timeout"
}

if [ -z "${ONLY_T38:-}" ]; then
echo "== 1. MecoFax -> Asterisk, G.711 (line without T.38)"; J=$(send 100 202); wait_job $J
fi
echo "== 2. MecoFax -> Asterisk, T.38";  J=$(send 101 201); wait_job $J
[ -n "${ONLY_T38:-}" ] && { docker logs mfx-ast > "$HERE/out/asterisk.log" 2>&1; docker logs mfx-app > "$HERE/out/mecofax.log" 2>&1; exit 0; }
echo "== 3. Asterisk -> MecoFax, G.711"
docker exec mfx-ast asterisk -rx "channel originate PJSIP/mecofax2 extension sendg711@tofax" >/dev/null; wait_rx 1
echo "== 4. Asterisk -> MecoFax, T.38"
docker exec mfx-ast asterisk -rx "channel originate PJSIP/mecofax extension sendt38@tofax" >/dev/null; wait_rx 2
echo "== Asterisk results:"; docker logs mfx-ast 2>&1 | grep -E "FAXRESULT" || true
docker exec mfx-ast ls -la /fax/in
mkdir -p "$HERE/out"; docker cp mfx-ast:/fax/in/. "$HERE/out/" >/dev/null 2>&1 || true
docker logs mfx-app > "$HERE/out/mecofax.log" 2>&1 || true
docker logs mfx-ast > "$HERE/out/asterisk.log" 2>&1 || true
echo "logs and received TIFFs in $HERE/out"
