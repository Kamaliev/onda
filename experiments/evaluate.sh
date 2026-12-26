#!/bin/sh
set -eu
dir=${1:?Provide a directory of voice samples}
shift
cargo build --release --locked -p rustcuster-core --example owner_lab
header=1
for owner in Samantha Daniel Fred Kathy Milena; do
    for other in Samantha Daniel Fred Kathy Milena; do
        if [ "$owner" != "$other" ]; then
            rows=$(target/release/examples/owner_lab "$@" "$dir/$owner-ref.wav" "$dir/$owner.wav" "$dir/$other.wav")
            printf '%s\n' "$rows" | awk -v owner="$owner" -v other="$other" -v header="$header" '
                NR==1 {if (header) print "owner,other," $0; next}
                {print owner "," other "," $0}'
            header=0
        fi
    done
done
