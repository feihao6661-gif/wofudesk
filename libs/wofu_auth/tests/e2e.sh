#!/bin/bash
# End-to-end test of wofu_auth against tests/mock_issuer.py.
#   bash tests/e2e.sh <path to wofu_auth_cli binary>
set -uo pipefail
CLI="$1"
HERE="$(cd "$(dirname "$0")" && pwd)"
PORT=18555
ISS="http://127.0.0.1:$PORT"
STORE="$(mktemp -d)/auth.json"
# access token lives 63s; the client refreshes when < 60s are left
python3 "$HERE/mock_issuer.py" $PORT wofudesk-test http://127.0.0.1:21190/oauth/callback 63 > /tmp/wofu_mock.log 2>&1 &
MOCK=$!
trap 'kill $MOCK 2>/dev/null' EXIT
sleep 2
run() { "$CLI" --issuer "$ISS" --client-id wofudesk-test --store "$STORE" --no-browser "$@"; }
fail=0
check() { if eval "$2"; then echo "  ✓ $1"; else echo "  ✗ $1"; fail=1; fi; }

echo "== 登录"
out=$(run login 2>&1); echo "  $out"
check "登录成功并验证了 ID Token" '[[ "$out" == 登录成功：测试用户* ]]'
check "令牌文件权限 600" '[[ $(stat -f %Lp "$STORE") == 600 ]]'
echo "== 调用"
out=$(run models); check "模型列表" '[[ "$out" == *qwen-mock* ]]'
out=$(run chat 你好); echo "  $out"; check "对话" '[[ "$out" == *你说的是：你好* ]]'
out=$(run stream 流式测试); echo "  $out"; check "流式对话" '[[ "$out" == *你说的是：流式测试* ]]'
out=$(run usage); check "用量" '[[ "$out" == *requests* ]]'
echo "== 过期后 3 个进程同时刷新"
sleep 4
pids=()
for i in 1 2 3; do (run models > /tmp/wofu_par_$i.txt 2>&1) & pids+=($!); done
wait "${pids[@]}"
for i in 1 2 3; do check "进程 $i 成功" 'grep -q qwen-mock /tmp/wofu_par_$i.txt'; done
st=$(curl -s $ISS/stats); echo "  mock: $st"
check "只刷新了 1 次" '[[ "$st" == *"\"refresh_ok\": 1"* ]]'
check "没有重放刷新令牌" '[[ "$st" == *"\"replay\": 0"* ]]'
echo "== 退出"
out=$(run logout); check "退出并撤销" '[[ "$out" == 已退出* ]]'
out=$(run whoami); check "已清除本地登录" '[[ "$out" == 未登录 ]]'
out=$(run models 2>&1); check "退出后不能调用" '[[ "$out" == *未登录* ]]'
st=$(curl -s $ISS/stats)
check "服务器收到撤销" '[[ "$st" == *"\"revoked\": "[1-9]* ]]'
check "协议违规 0 次" '[[ "$st" == *"\"violations\": 0"* ]]'
grep VIOLATION /tmp/wofu_mock.log && fail=1
[ $fail = 0 ] && echo "全部通过" || { echo "有失败项"; exit 1; }
