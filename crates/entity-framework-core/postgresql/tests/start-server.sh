#!/usr/bin/env bash
# Starts a PostgreSQL server for the tests, with a database directory of its
# own and every way to sign in that the driver supports.
#
#   tests/start-server.sh /tmp/rustnet-postgres 54329
#
# Not as root, which PostgreSQL refuses. `initdb` must be in the PATH, or in
# /usr/lib/postgresql. Everything is in the directory, which must not exist
# yet. Then, in another terminal:
#
#   export RUSTNET_TEST_POSTGRES='Host=localhost;Port=54329;Username=postgres;Password=postgres'
#   export RUSTNET_TEST_POSTGRES_CERTIFICATES=/tmp/rustnet-postgres/certificates
#   cargo test -p rustnet-entity-framework-core-postgresql
set -euo pipefail

directory=${1:?the directory to create}
port=${2:-5432}

if ! command -v initdb > /dev/null; then
    PATH="$(ls -d /usr/lib/postgresql/*/bin | sort -V | tail -n 1):$PATH"
fi

mkdir -p "$directory/certificates"
cd "$directory"

# An authority, the server's certificate for "localhost" (so 127.0.0.1 is a
# wrong name), one for the user `with_certificate`, and one from nobody.
(
    cd certificates
    for name in ca server client other; do
        openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:P-256 -out "$name.key" 2> /dev/null
    done
    openssl req -x509 -new -key ca.key -subj "/CN=Test authority" -days 30 -out ca.pem
    openssl req -x509 -new -key other.key -subj "/CN=Other authority" -days 30 -out other.pem
    sign() {
        openssl req -new -key "$1.key" -subj "/CN=$2" |
            openssl x509 -req -CA ca.pem -CAkey ca.key -CAcreateserial -days 30 -extfile <(printf '%s' "$3") -out "$1.pem" 2> /dev/null
    }
    sign server localhost "subjectAltName=DNS:localhost"
    sign client with_certificate "extendedKeyUsage=clientAuth"
    # The server insists on it. The tests must be able to read the others.
    chmod 600 server.key
    chmod 644 client.key
)

echo postgres > password
initdb --pgdata=data --username=postgres --pwfile=password --auth=scram-sha-256 --encoding=UTF8 --locale=C > /dev/null

# The settings of a user come from the first line that fits.
cat > data/pg_hba.conf <<'RULES'
host      all  with_md5          all  md5
host      all  with_cleartext    all  password
hostssl   all  with_certificate  all  cert
hostssl   all  only_encrypted    all  scram-sha-256
hostnossl all  only_plain        all  scram-sha-256
host      all  only_encrypted,only_plain,with_certificate  all  reject
local     all  all                    scram-sha-256
host      all  all               all  scram-sha-256
RULES

cat >> data/postgresql.conf <<SETTINGS
port = $port
listen_addresses = '*'
unix_socket_directories = '$PWD'
max_connections = 300
fsync = off
ssl = on
ssl_cert_file = '$PWD/certificates/server.pem'
ssl_key_file = '$PWD/certificates/server.key'
ssl_ca_file = '$PWD/certificates/ca.pem'
SETTINGS

postgres --single -D data postgres > /dev/null <<'SQL'
CREATE ROLE with_cleartext LOGIN PASSWORD 'secret'
CREATE ROLE only_encrypted LOGIN PASSWORD 'secret'
CREATE ROLE only_plain LOGIN PASSWORD 'secret'
CREATE ROLE with_certificate LOGIN
CREATE ROLE without_rights LOGIN PASSWORD 'secret'
SET password_encryption = 'md5'
CREATE ROLE with_md5 LOGIN PASSWORD 'secret'
SQL

exec postgres -D data
