#!/bin/sh
# The gate already redirects the process's output to its log. macOS nohup
# tries to detach from a console that the guest does not have.
trap '' HUP
exec "$@"
