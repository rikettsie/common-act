create table comments (
    id                    uuid primary key default uuidv7(),
    community_id          uuid not null,
    subject_id            uuid not null,
    author_membership_id  uuid not null,
    kind                  comment_kind not null default 'comment',
    body                  text not null,
    created_at            timestamptz not null default now(),
    edited_at             timestamptz,
    deleted_at            timestamptz,

    unique (id, community_id),
    unique (id, subject_id),
    foreign key (subject_id, community_id) references subjects (id, community_id),
    foreign key (author_membership_id, community_id) references memberships (id, community_id),
    constraint comments_body_length check (char_length(btrim(body)) between 1 and 10000),
    constraint comments_edit_after_creation check (edited_at is null or edited_at >= created_at)
);
create index comments_by_subject on comments (subject_id, created_at);

create table stored_files (
    id                         uuid primary key default uuidv7(),
    community_id               uuid not null references communities (id),
    purpose                    file_purpose not null,
    subject_id                 uuid,
    comment_id                 uuid,
    uploaded_by_membership_id  uuid,
    storage_key                text not null unique,
    original_name              text not null,
    content_type               text not null,
    size_bytes                 bigint not null,
    sha256                     bytea not null,
    created_at                 timestamptz not null default now(),
    deleted_at                 timestamptz,
    deleted_by_membership_id   uuid,

    unique (id, community_id),
    foreign key (subject_id, community_id) references subjects (id, community_id),
    -- Une pièce jointe de commentaire appartient au sujet de ce commentaire.
    foreign key (comment_id, subject_id) references comments (id, subject_id),
    foreign key (uploaded_by_membership_id, community_id) references memberships (id, community_id),
    foreign key (deleted_by_membership_id, community_id) references memberships (id, community_id),

    constraint stored_files_attachment_has_subject check (
        (purpose = 'attachment' and subject_id is not null and uploaded_by_membership_id is not null)
        or (purpose = 'community_logo' and subject_id is null and comment_id is null)
    ),
    constraint stored_files_content_type check (
        content_type in ('image/jpeg', 'image/png', 'image/heic',
                         'audio/mpeg', 'audio/mp4', 'audio/ogg',
                         'application/pdf')
    ),
    constraint stored_files_logo_is_image check (
        purpose <> 'community_logo' or content_type in ('image/jpeg', 'image/png')
    ),
    constraint stored_files_size check (size_bytes between 1 and 20971520),   -- 20 Mo
    constraint stored_files_sha256_length check (octet_length(sha256) = 32),
    constraint stored_files_name_length check (char_length(original_name) between 1 and 255),
    constraint stored_files_deletion_consistency check (
        (deleted_at is null and deleted_by_membership_id is null)
        or (deleted_at is not null and (deleted_by_membership_id is not null or purpose = 'community_logo'))
    )
);
create index stored_files_by_subject on stored_files (subject_id) where deleted_at is null;

alter table communities
    add constraint communities_logo_fk foreign key (logo_file_id, id)
    references stored_files (id, community_id) deferrable initially deferred;
