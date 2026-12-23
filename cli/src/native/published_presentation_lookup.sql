WITH launches AS MATERIALIZED (
    SELECT id,record FROM presentation_rows WHERE role='launch'
      AND json_extract(record,'$.observedBrowserId')=?1 AND json_extract(record,'$.observedPid')=?2
), releases AS MATERIALIZED (
    SELECT r.id,r.record FROM launches l CROSS JOIN presentation_rows r INDEXED BY presentation_assignment
      ON json_extract(r.record,'$.assignment.assignmentId')=json_extract(l.record,'$.intent.assignment.assignmentId')
     WHERE r.role='release'
    UNION
    SELECT r.id,r.record FROM launches l CROSS JOIN presentation_rows r ON r.role='release' AND r.id=(
        SELECT id FROM presentation_rows INDEXED BY presentation_desktop WHERE role='release'
          AND json_extract(record,'$.assignment.desktopId')=json_extract(l.record,'$.intent.assignment.desktopId')
          AND json_extract(record,'$.assignment.generation')>json_extract(l.record,'$.intent.assignment.generation') LIMIT 1)
    UNION
    SELECT r.id,r.record FROM launches l CROSS JOIN presentation_rows r ON r.role='release' AND r.id=(
        SELECT id FROM presentation_pending_release WHERE desktop_id=json_extract(l.record,'$.intent.assignment.desktopId') LIMIT 1)
)
SELECT json_object(
    'records',(SELECT json_group_object(id,json(record)) FROM launches),
    'release_fences',(SELECT json_group_object(id,json(record)) FROM releases),
    'release_outcomes',(SELECT json_group_object(o.id,json(o.record)) FROM releases r
        CROSS JOIN presentation_rows o ON o.role='outcome' AND o.id=r.id))
