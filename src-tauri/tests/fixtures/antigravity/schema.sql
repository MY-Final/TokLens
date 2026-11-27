-- Synthetic Antigravity conversation database (schema only; no real rows).
CREATE TABLE `trajectory_meta` (
  `trajectory_id` text,
  `cascade_id` text,
  `trajectory_type` integer,
  `source` integer,
  PRIMARY KEY (`trajectory_id`)
);
CREATE TABLE `steps` (
  `idx` integer,
  `step_type` integer NOT NULL DEFAULT 0,
  `status` integer NOT NULL DEFAULT 0,
  `has_subtrajectory` numeric NOT NULL DEFAULT false,
  `metadata` blob,
  `error_details` blob,
  `permissions` blob,
  `task_details` blob,
  `render_info` blob,
  `step_payload` blob,
  `step_format` integer NOT NULL DEFAULT 0,
  PRIMARY KEY (`idx`)
);
CREATE TABLE `gen_metadata` (
  `idx` integer,
  `data` blob,
  `size` integer NOT NULL DEFAULT 0,
  PRIMARY KEY (`idx`)
);
CREATE TABLE `executor_metadata` (`idx` integer, `data` blob, PRIMARY KEY (`idx`));
CREATE TABLE `parent_references` (`idx` integer, `data` blob, PRIMARY KEY (`idx`));
CREATE TABLE `trajectory_metadata_blob` (`id` text DEFAULT "main", `data` blob, PRIMARY KEY (`id`));
CREATE TABLE `battle_mode_infos` (`idx` integer, `data` blob, PRIMARY KEY (`idx`));
