-- ASX unified schema, as ordered migrations. Each migration runs once, inside one database
-- transaction, and is recorded in asx_migrations. Never edit a shipped migration: append a new one.
--
-- Platform rules these statements follow (americasm-mysql on SQLite):
--   * MySQL dialect, one statement per entry, at most 2048 characters each, no comments.
--   * Keys: only PRIMARY KEY, UNIQUE, FOREIGN KEY and CHECK survive translation; plain KEY/INDEX
--     entries are dropped. Lookup indexes are therefore UNIQUE composites that end in the primary
--     key (for example UNIQUE (citizenid, id)), which index the leading column for free.
--   * Foreign keys are enforced. Deleting a character cascades to everything it owns.
--   * CHECK constraints are the last line of defence against negative balances, bad states and
--     out-of-range vehicle health: a statement that breaks one fails and its transaction rolls back.
--   * Times are unix seconds (INT). JSON lives in LONGTEXT and is written by Lua only.

ASX_SCHEMA = {
    {
        version = 1,
        name = "core identity, characters and jobs",
        statements = {
            [[CREATE TABLE IF NOT EXISTS asx_users (
                identifier VARCHAR(80) NOT NULL,
                display_name VARCHAR(64) NOT NULL DEFAULT '',
                max_slots INT NULL CHECK (max_slots IS NULL OR (max_slots >= 1 AND max_slots <= 8)),
                created_at INT NOT NULL,
                last_seen INT NOT NULL,
                PRIMARY KEY (identifier)
            )]],
            [[CREATE TABLE IF NOT EXISTS asx_characters (
                citizenid VARCHAR(12) NOT NULL,
                identifier VARCHAR(80) NOT NULL,
                slot INT NOT NULL CHECK (slot >= 1 AND slot <= 8),
                firstname VARCHAR(32) NOT NULL,
                lastname VARCHAR(32) NOT NULL,
                dob VARCHAR(10) NOT NULL,
                sex VARCHAR(1) NOT NULL CHECK (sex IN ('m', 'f', 'x')),
                height INT NOT NULL CHECK (height >= 120 AND height <= 230),
                phone VARCHAR(16) NULL,
                cash BIGINT NOT NULL DEFAULT 0 CHECK (cash >= 0 AND cash <= 1000000000000),
                bank BIGINT NOT NULL DEFAULT 0 CHECK (bank >= 0 AND bank <= 1000000000000),
                black_money BIGINT NOT NULL DEFAULT 0 CHECK (black_money >= 0 AND black_money <= 1000000000000),
                job VARCHAR(32) NOT NULL DEFAULT 'unemployed',
                job_grade INT NOT NULL DEFAULT 0,
                job_onduty TINYINT NOT NULL DEFAULT 0,
                metadata LONGTEXT NOT NULL,
                position LONGTEXT NULL,
                skin LONGTEXT NULL,
                playtime INT NOT NULL DEFAULT 0,
                created_at INT NOT NULL,
                last_played INT NOT NULL,
                PRIMARY KEY (citizenid),
                UNIQUE (identifier, slot),
                UNIQUE (phone),
                FOREIGN KEY (identifier) REFERENCES asx_users (identifier) ON DELETE CASCADE
            )]],
            [[CREATE TABLE IF NOT EXISTS asx_jobs (
                name VARCHAR(32) NOT NULL,
                label VARCHAR(64) NOT NULL,
                kind VARCHAR(16) NOT NULL DEFAULT 'civ' CHECK (kind IN ('civ', 'leo', 'ems', 'mechanic', 'gov')),
                whitelisted TINYINT NOT NULL DEFAULT 0,
                PRIMARY KEY (name)
            )]],
            [[CREATE TABLE IF NOT EXISTS asx_job_grades (
                job_name VARCHAR(32) NOT NULL,
                grade INT NOT NULL CHECK (grade >= 0 AND grade <= 50),
                name VARCHAR(32) NOT NULL,
                label VARCHAR(64) NOT NULL,
                salary INT NOT NULL DEFAULT 0 CHECK (salary >= 0 AND salary <= 1000000),
                is_boss TINYINT NOT NULL DEFAULT 0,
                PRIMARY KEY (job_name, grade),
                FOREIGN KEY (job_name) REFERENCES asx_jobs (name) ON DELETE CASCADE
            )]],
            [[CREATE TABLE IF NOT EXISTS asx_audit (
                id INT NOT NULL AUTO_INCREMENT,
                created_at INT NOT NULL,
                action VARCHAR(48) NOT NULL,
                actor VARCHAR(80) NULL,
                target VARCHAR(80) NULL,
                amount BIGINT NULL,
                data LONGTEXT NULL,
                PRIMARY KEY (id)
            )]],
        },
    },
    {
        version = 2,
        name = "economy: societies, ledger and invoices",
        statements = {
            [[CREATE TABLE IF NOT EXISTS asx_society_accounts (
                society VARCHAR(32) NOT NULL,
                balance BIGINT NOT NULL DEFAULT 0 CHECK (balance >= 0 AND balance <= 1000000000000),
                updated_at INT NOT NULL,
                PRIMARY KEY (society)
            )]],
            [[CREATE TABLE IF NOT EXISTS asx_bank_transactions (
                id INT NOT NULL AUTO_INCREMENT,
                account_kind VARCHAR(8) NOT NULL CHECK (account_kind IN ('personal', 'society')),
                account_id VARCHAR(32) NOT NULL,
                kind VARCHAR(16) NOT NULL,
                amount BIGINT NOT NULL CHECK (amount > 0),
                balance_after BIGINT NOT NULL CHECK (balance_after >= 0),
                counterparty VARCHAR(80) NULL,
                note VARCHAR(128) NULL,
                created_at INT NOT NULL,
                PRIMARY KEY (id),
                UNIQUE (account_id, id)
            )]],
            [[CREATE TABLE IF NOT EXISTS asx_invoices (
                id INT NOT NULL AUTO_INCREMENT,
                recipient VARCHAR(12) NOT NULL,
                sender VARCHAR(12) NULL,
                society VARCHAR(32) NULL,
                label VARCHAR(96) NOT NULL,
                amount BIGINT NOT NULL CHECK (amount > 0 AND amount <= 100000000),
                status VARCHAR(10) NOT NULL DEFAULT 'unpaid' CHECK (status IN ('unpaid', 'paid', 'declined', 'cancelled')),
                created_at INT NOT NULL,
                due_at INT NOT NULL,
                settled_at INT NULL,
                PRIMARY KEY (id),
                UNIQUE (recipient, id),
                FOREIGN KEY (recipient) REFERENCES asx_characters (citizenid) ON DELETE CASCADE,
                FOREIGN KEY (sender) REFERENCES asx_characters (citizenid) ON DELETE SET NULL
            )]],
        },
    },
    {
        version = 3,
        name = "items: containers and slots",
        statements = {
            [[CREATE TABLE IF NOT EXISTS asx_stashes (
                inv_id VARCHAR(64) NOT NULL,
                kind VARCHAR(12) NOT NULL CHECK (kind IN ('player', 'stash', 'trunk', 'glovebox', 'drop', 'society', 'property')),
                label VARCHAR(64) NOT NULL,
                owner VARCHAR(12) NULL,
                max_slots INT NOT NULL CHECK (max_slots >= 1 AND max_slots <= 200),
                max_weight INT NOT NULL CHECK (max_weight >= 0 AND max_weight <= 10000000),
                coords LONGTEXT NULL,
                expires_at INT NULL,
                created_at INT NOT NULL,
                PRIMARY KEY (inv_id),
                UNIQUE (owner, inv_id),
                FOREIGN KEY (owner) REFERENCES asx_characters (citizenid) ON DELETE CASCADE
            )]],
            [[CREATE TABLE IF NOT EXISTS asx_inventory (
                inv_id VARCHAR(64) NOT NULL,
                slot INT NOT NULL CHECK (slot >= 1 AND slot <= 200),
                item VARCHAR(48) NOT NULL,
                count INT NOT NULL CHECK (count >= 1 AND count <= 1000000),
                metadata LONGTEXT NULL,
                PRIMARY KEY (inv_id, slot),
                FOREIGN KEY (inv_id) REFERENCES asx_stashes (inv_id) ON DELETE CASCADE
            )]],
        },
    },
    {
        version = 4,
        name = "world: vehicles, keys and properties",
        statements = {
            [[CREATE TABLE IF NOT EXISTS asx_vehicles (
                plate VARCHAR(8) NOT NULL,
                citizenid VARCHAR(12) NOT NULL,
                model VARCHAR(48) NOT NULL,
                job VARCHAR(32) NULL,
                mods LONGTEXT NULL,
                fuel DOUBLE NOT NULL DEFAULT 100 CHECK (fuel >= 0 AND fuel <= 100),
                engine_health DOUBLE NOT NULL DEFAULT 1 CHECK (engine_health >= 0 AND engine_health <= 1),
                body_health DOUBLE NOT NULL DEFAULT 1 CHECK (body_health >= 0 AND body_health <= 1),
                state VARCHAR(8) NOT NULL DEFAULT 'stored' CHECK (state IN ('stored', 'out', 'impound')),
                garage VARCHAR(32) NOT NULL,
                impound_fee INT NOT NULL DEFAULT 0 CHECK (impound_fee >= 0),
                state_changed_at INT NOT NULL,
                created_at INT NOT NULL,
                PRIMARY KEY (plate),
                UNIQUE (citizenid, plate),
                FOREIGN KEY (citizenid) REFERENCES asx_characters (citizenid) ON DELETE CASCADE
            )]],
            [[CREATE TABLE IF NOT EXISTS asx_vehicle_keys (
                plate VARCHAR(8) NOT NULL,
                citizenid VARCHAR(12) NOT NULL,
                granted_by VARCHAR(12) NULL,
                created_at INT NOT NULL,
                PRIMARY KEY (plate, citizenid),
                UNIQUE (citizenid, plate),
                FOREIGN KEY (plate) REFERENCES asx_vehicles (plate) ON DELETE CASCADE,
                FOREIGN KEY (citizenid) REFERENCES asx_characters (citizenid) ON DELETE CASCADE
            )]],
            [[CREATE TABLE IF NOT EXISTS asx_properties (
                id VARCHAR(32) NOT NULL,
                owner VARCHAR(12) NULL,
                purchase_price BIGINT NOT NULL DEFAULT 0 CHECK (purchase_price >= 0),
                wardrobe LONGTEXT NULL,
                purchased_at INT NULL,
                PRIMARY KEY (id),
                UNIQUE (owner, id),
                FOREIGN KEY (owner) REFERENCES asx_characters (citizenid) ON DELETE SET NULL
            )]],
            [[CREATE TABLE IF NOT EXISTS asx_property_keys (
                property_id VARCHAR(32) NOT NULL,
                citizenid VARCHAR(12) NOT NULL,
                created_at INT NOT NULL,
                PRIMARY KEY (property_id, citizenid),
                UNIQUE (citizenid, property_id),
                FOREIGN KEY (property_id) REFERENCES asx_properties (id) ON DELETE CASCADE,
                FOREIGN KEY (citizenid) REFERENCES asx_characters (citizenid) ON DELETE CASCADE
            )]],
        },
    },
    {
        version = 5,
        name = "police: warrants and reports",
        statements = {
            [[CREATE TABLE IF NOT EXISTS asx_warrants (
                id INT NOT NULL AUTO_INCREMENT,
                citizenid VARCHAR(12) NOT NULL,
                reason VARCHAR(160) NOT NULL,
                issued_by VARCHAR(12) NULL,
                active INT NOT NULL DEFAULT 1 CHECK (active IN (0, 1)),
                created_at INT NOT NULL,
                cleared_at INT NULL,
                PRIMARY KEY (id),
                UNIQUE (citizenid, id),
                FOREIGN KEY (citizenid) REFERENCES asx_characters (citizenid) ON DELETE CASCADE,
                FOREIGN KEY (issued_by) REFERENCES asx_characters (citizenid) ON DELETE SET NULL
            )]],
            [[CREATE TABLE IF NOT EXISTS asx_police_reports (
                id INT NOT NULL AUTO_INCREMENT,
                title VARCHAR(96) NOT NULL,
                body VARCHAR(2000) NOT NULL,
                author VARCHAR(12) NULL,
                subject VARCHAR(12) NULL,
                created_at INT NOT NULL,
                PRIMARY KEY (id),
                UNIQUE (subject, id),
                FOREIGN KEY (author) REFERENCES asx_characters (citizenid) ON DELETE SET NULL,
                FOREIGN KEY (subject) REFERENCES asx_characters (citizenid) ON DELETE SET NULL
            )]],
        },
    },
    {
        version = 6,
        name = "items: props set down in the world",
        statements = {
            [[CREATE TABLE IF NOT EXISTS asx_placed (
                id VARCHAR(32) NOT NULL,
                citizenid VARCHAR(12) NOT NULL,
                item VARCHAR(48) NOT NULL,
                metadata LONGTEXT NULL,
                x DOUBLE NOT NULL,
                y DOUBLE NOT NULL,
                z DOUBLE NOT NULL,
                heading DOUBLE NOT NULL,
                bucket INT NOT NULL DEFAULT 0,
                created_at INT NOT NULL,
                PRIMARY KEY (id),
                UNIQUE (citizenid, id),
                FOREIGN KEY (citizenid) REFERENCES asx_characters (citizenid) ON DELETE CASCADE
            )]],
        },
    },
}
