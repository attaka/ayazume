#!/bin/sh
# Install the OpenCode version the harness was tested with.
set -e
npm install -g opencode-ai@1.19.6
opencode --version
