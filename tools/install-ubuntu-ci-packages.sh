#!/usr/bin/env bash
set -euo pipefail

options=(-o Acquire::Retries=2 -o Acquire::http::Timeout=20 -o Acquire::https::Timeout=20)
if [[ "${1:-}" == --update ]]; then
    shift
    install=(apt-get "${options[@]}" install -y --no-install-recommends "$@")
    update=(apt-get -o Acquire::http::Timeout=15 -o Acquire::https::Timeout=15 update --error-on=any -qq)
    download_packages() {
        sudo timeout --kill-after=5s "$1" "${update[@]}" &&
            sudo timeout --kill-after=5s "$2" "${install[@]}" --download-only
    }

    # A mirror may serve indexes while still timing out on package downloads.
    # Check both before allowing apt to change any installed packages.
    if ! download_packages 90s 150s; then
        echo 'Ubuntu runner mirror unavailable. Retrying with the Linux Kernel Archives mirror.'
        # Change only archive URLs. Keep suites, security pockets, and Ubuntu's signing keys.
        for source in /etc/apt/sources.list /etc/apt/sources.list.d/ubuntu.{sources,list} /etc/apt/apt-mirrors*.txt /etc/apt/apt-mirrors/*; do
            if [[ -f "$source" ]]; then
                sudo sed -Ei 's#https?://(([a-z0-9-]+\.)*archive|security)\.ubuntu\.com/ubuntu/?#https://mirrors.edge.kernel.org/ubuntu/#g' "$source"
            fi
        done
        download_packages 180s 240s
    fi
    sudo "${install[@]}" --no-download
else
    sudo apt-get "${options[@]}" install -y --no-install-recommends "$@"
fi
