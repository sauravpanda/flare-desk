#!/bin/sh
# Runs the Rust tests that start another process, with nothing beside them. A
# starting program briefly holds copies of every open socket and lock file of
# the process that starts it, which breaks tests that close or release theirs.
# So these are ignored in the normal run. List every such test here by name.
set -eu
cd "$(dirname "$0")/.."
set -- \
  runtime::native_tests::an_abort_during_a_reply_keeps_the_chat_and_offers_a_retry_on_reopening \
  models::models_tests::a_download_that_runs_out_of_room_says_so_and_resumes_after_reopening
# Only a Mac has the Keychain.
if [ "$(uname)" = Darwin ]; then
  set -- "$@" \
    gmail::tests::an_item_of_another_program_is_replaced_without_reading_it
fi
for test in "$@"; do
  output=$(cargo test --locked --manifest-path src-tauri/Cargo.toml --lib -- \
    --exact --ignored --test-threads=1 "$test" 2>&1) || {
    echo "$output"
    exit 1
  }
  # A name that matches nothing would pass otherwise.
  case $output in
    *"test $test ... ok"*) echo "ok: $test" ;;
    *)
      echo "$output"
      echo "Not found or not run: $test" >&2
      exit 1
      ;;
  esac
done
