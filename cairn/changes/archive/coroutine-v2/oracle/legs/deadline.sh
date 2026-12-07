# A server that accepts the connection and never writes: over TLS, the
# handshake waits; over plain HTTP, the response does. Each case takes a
# minute or more.

run dl-tls -- -a silenttls calendar list
run dl-plain -- -a silentplain calendar list
