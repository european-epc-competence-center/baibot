## Trigger

Scripts running in the same pod can ask the bot to answer in a room it has already joined. The bot does not run those scripts. Scheduling them is up to you.

Set `trigger.dir` (or `BAIBOT_TRIGGER_DIR`) to a directory the bot can read and your scripts can write. Leave it unset to disable this. The directory has to exist before the bot starts. In the [container](./installation.md#-running-in-a-container) the root filesystem is read-only, so put this directory on the data volume.

A trigger is a file whose name ends in `.trigger`. The first line is a room id (`!room:server`). Everything after it is the prompt for that room's text-generation agent.

Before anything else, the bot checks that it is a member of that room. It does not ask the model otherwise, and the file stays until the bot has joined. The reply is posted in the room. An empty reply is not posted.

Write the file under another name, then rename it to `*.trigger`, so the bot never reads a half-written file:

```sh
#!/bin/sh
dir=/data/triggers
draft=$(mktemp "$dir/.draft.XXXXXX")
cat > "$draft" <<EOF
!ops:example.com
Disk usage on storage-1 is 91%.
EOF
mv "$draft" "$dir/disk-$(date +%s).trigger"
```

Once the bot is a member, it deletes the file and asks the model. The room needs a text-generation agent.
