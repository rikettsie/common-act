create type membership_role   as enum ('owner', 'co_member', 'syndic');
create type membership_status as enum ('invited', 'active', 'declined', 'removed');

create type subject_visibility as enum ('public', 'private');
create type subject_status as enum (
    'pending', 'open', 'decided', 'handed_to_syndic', 'acknowledged', 'done',
    'abandoned', 'withdrawn'
);
create type decision_outcome as enum ('adopted', 'rejected');

create type poll_status  as enum ('open', 'closed', 'certified', 'not_certified');
create type poll_outcome as enum ('adopted', 'rejected', 'rejected_no_votes');
create type vote_choice  as enum ('yes', 'no', 'abstain');
create type vote_channel as enum ('app', 'email');

create type cs_motion_kind   as enum ('poll_certification', 'subject_abandonment');
create type cs_motion_status as enum ('pending', 'approved', 'rejected');

create type comment_kind  as enum ('comment', 'syndic_response');
create type file_purpose  as enum ('attachment', 'community_logo');
create type token_purpose as enum ('login', 'invitation', 'vote', 'syndic_action');
create type actor_kind    as enum ('member', 'syndic_link', 'platform_admin', 'system');
create type job_status    as enum ('pending', 'running', 'done', 'dead');
