# The proxy rules, over Graph through the responder. Every case keeps a
# valid variable or key in reach, so that no binary ever reaches the real
# Graph origin, whatever rule it follows.

P="http://127.0.0.1:$RESPONDER_PORT"

run px-all all_proxy="$P" -- -a envproxy msgraph profile get
run px-https https_proxy="$P" -- -a envproxy msgraph profile get
run px-upper ALL_PROXY="$P" -- -a envproxy msgraph profile get
run px-empty-first all_proxy= https_proxy="$P" -- -a envproxy msgraph profile get
run px-invalid-first all_proxy=htp://127.0.0.1:$RESPONDER_PORT https_proxy="$P" -- -a envproxy msgraph profile get
run px-noscheme-first all_proxy=127.0.0.1:$RESPONDER_PORT https_proxy="$P" -- -a envproxy msgraph profile get
run px-https-scheme https_proxy="https://127.0.0.1:$RESPONDER_PORT" -- -a envproxy msgraph profile get
run px-socks-nopass all_proxy=socks5://alice@127.0.0.1:1 https_proxy="$P" -- -a envproxy msgraph profile get
run px-key-https -- -a httpsproxy msgraph profile get
run px-key-creds -- -a credproxy msgraph profile get
run px-key-over-env all_proxy=http://127.0.0.1:1 -- -a mg msgraph profile get
