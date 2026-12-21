DROP INDEX IF EXISTS orchestration_v2_projection_messages_deferred_command_idx
--;;

    CREATE INDEX orchestration_v2_projection_messages_deferred_command_idx
    ON orchestration_v2_projection_messages(thread_id, created_at, message_id)
    WHERE role = 'user' AND json_valid(payload_json) AND trim(json_extract(payload_json, '$.text'), ' 	
                 　﻿') GLOB '/*'
  