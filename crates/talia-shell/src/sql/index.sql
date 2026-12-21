-- Upstream's statement, written by upstream/make-fixtures.mjs.
SELECT
          t.thread_id,
          t.project_id,
          CASE WHEN json_valid(t.payload_json) THEN json_extract(t.payload_json, '$.lineage.relationshipToParent') END AS relationship_to_parent,
          CASE WHEN json_valid(t.payload_json) THEN json_extract(t.payload_json, '$.lineage.parentThreadId') END AS parent_thread_id,
          CASE WHEN json_valid(t.payload_json) THEN json_extract(t.payload_json, '$.lineage.rootThreadId') END AS root_thread_id,
          CASE WHEN json_valid(t.payload_json) THEN json_extract(t.payload_json, '$.lineage.sideChat') END AS side_chat,
          CASE WHEN json_valid(t.payload_json) THEN json_extract(t.payload_json, '$.delegatedFrom.environmentId') END AS delegated_from_environment_id,
          CASE WHEN json_valid(t.payload_json) THEN json_extract(t.payload_json, '$.delegatedFrom.threadId') END AS delegated_from_thread_id,
          CASE WHEN json_valid(t.payload_json) THEN json_extract(t.payload_json, '$.delegatedFrom.title') END AS delegated_from_title,
          CASE WHEN json_valid(t.payload_json) THEN json_extract(t.payload_json, '$.settledOverride') END AS settled_override,
          CASE WHEN json_valid(t.payload_json) THEN json_extract(t.payload_json, '$.settledAt') END AS settled_at,
          CASE WHEN json_valid(t.payload_json) THEN json_extract(t.payload_json, '$.pinnedAt') END AS pinned_at,
          CASE WHEN json_valid(t.payload_json) THEN json_extract(t.payload_json, '$.pinOrderKey') END AS pin_order_key,
          CASE WHEN json_valid(t.payload_json) THEN json_extract(t.payload_json, '$.snoozedUntil') END AS snoozed_until,
          -- A superset of isLiveSubagentShell: the sources of its run status, pending request,
          -- and pending background work. Each source is one list for the whole read, found
          -- through its partial index, so finished threads cost no lookups.
          (
      t.thread_id IN (
      SELECT r.thread_id FROM orchestration_v2_projection_runs r
      WHERE r.status IN ('queued', 'preparing', 'starting', 'running', 'waiting')
    )
      -- Matches migration 079's partial index: an open delegated completion delivery can hold a
      -- completed parent in running until its wake run starts.
      OR t.thread_id IN (
        SELECT r.thread_id FROM orchestration_v2_projection_runs r
        WHERE CASE WHEN json_valid(r.payload_json)
          THEN json_type(r.payload_json, '$.delegatedCompletion.delivery') = 'object'
          ELSE 0 END
      )
      OR t.thread_id IN (
        SELECT request.thread_id FROM orchestration_v2_projection_runtime_requests request
        WHERE request.status = 'pending'
      )
      -- Same predicates as the shell's pending item and link reads, for their partial indexes.
      OR t.thread_id IN (
        SELECT item.thread_id
        FROM orchestration_v2_projection_turn_items item INDEXED BY orchestration_v2_projection_turn_items_shell_pending_idx
        WHERE item.type IN ('command_execution', 'dynamic_tool', 'subagent')
          AND item.status NOT IN ('completed', 'interrupted', 'failed', 'cancelled')
      )
      OR t.thread_id IN (
        SELECT link_request.thread_id FROM orchestration_v2_projection_turn_items link_request
        WHERE link_request.type = 'link_request' AND link_request.status = 'waiting'
      )
      OR t.thread_id IN (
      SELECT n.thread_id FROM orchestration_v2_projection_nodes n
        INDEXED BY orchestration_v2_projection_nodes_live_idx
      WHERE n.status IN ('pending', 'starting', 'running', 'waiting')
        AND n.kind = 'root_turn' AND n.run_id IS NULL
    )
      OR t.thread_id IN (
        SELECT provider_thread.thread_id
        FROM orchestration_v2_projection_provider_threads provider_thread
        WHERE
      CASE WHEN json_valid(provider_thread.payload_json)
        THEN json_array_length(provider_thread.payload_json, '$.pendingBackgroundTasks') > 0
        ELSE 0 END

      )
      -- One list for the whole read: only watch candidates parse their links. CASE, not AND:
      -- SQLite 3.50 evaluates both AND operands here.
      OR t.thread_id IN (
        SELECT w.thread_id FROM orchestration_v2_projection_threads w
          INDEXED BY orchestration_v2_projection_threads_pull_request_watch_idx
        WHERE deleted_at IS NULL AND archived_at IS NULL
  AND (instr(payload_json, '"watch"') > 0 OR instr(payload_json, char(92) || 'u00') > 0)
          AND CASE WHEN (CASE WHEN json_valid(w.payload_json)
              THEN json_type(w.payload_json, '$.pullRequests[0]') END) IS NOT NULL
            THEN EXISTS (
              SELECT 1 FROM json_each(w.payload_json, '$.pullRequests') link
              WHERE json_type(link.value, '$.watch') IS NOT NULL
            )
            ELSE 0 END
      )
    ) AS may_be_live,
          -- One list for the whole read, from the partial index alone. Pinned: SQLite otherwise
          -- picks child_thread_idx and parses every remote task's payload.
          t.thread_id IN (
            SELECT thread_id FROM orchestration_v2_projection_subagents
              INDEXED BY orchestration_v2_projection_subagents_remote_idx
            WHERE origin = 'app_owned' AND child_thread_id IS NULL
  AND json_valid(payload_json) AND json_type(payload_json, '$.remoteChild') = 'object'
          ) AS has_remote_tasks
        -- Pinned: with ANALYZE stats SQLite may pick project_settled_idx and seek every row.
        FROM orchestration_v2_projection_threads t
          INDEXED BY orchestration_v2_projection_threads_active_shell_idx
        WHERE t.deleted_at IS NULL
          AND t.archived_at IS NULL
        ORDER BY t.updated_at ASC, t.thread_id ASC
