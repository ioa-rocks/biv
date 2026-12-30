#!/bin/sh
# Same object, revision and basename in two different buckets.
set -eu
state=$1
if [ "${2:-}" = buckets ]; then
    while [ ! -f "$state/ready" ]; do test -d "$state"; sleep .01; done
    test ! -f "$state/offline"
    printf '%064d\tAlpha\n%064d\tBeta\n' 1 2
    exit
fi
catalog=
while IFS="$(printf '\t')" read -r action id folder; do
    test ! -f "$state/offline"
    case "$action" in
        list)
            if [ -z "$folder" ]; then
                printf 'dir\tTrip\n'
            else
                test "$folder" = Trip
                printf 'file\t%s/%032d/%064d\tother.jpg\n' "$id" 3 4
                printf 'file\t%s/%032d/%064d\tsame.jpg\tBlossom\n' "$id" 5 6
            fi
            echo end ;;
        catalog)
            catalog=1
            size=$(wc -c < test/flower.jpg)
            printf 'file\t%s/%032d/%064d\t%s\tTrip/remote.jpg\tBlossom\n' "$id" 7 8 "$size"
            echo end ;;
        read)
            if [ -n "$catalog" ] && [ ! -f "$state/held" ]; then
                printf 'error\tOriginal not held\n'
            else
                echo "$id" >> "$state/reads"
                wc -c < test/flower.jpg
                cat test/flower.jpg
            fi ;;
        *) exit 1 ;;
    esac
done
