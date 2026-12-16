# frozen_string_literal: true

require "base64"
require "json"
require "openssl"

module Railwork
  module Postgres
    class Error < StandardError
      attr_reader :sqlstate

      def initialize(message, sqlstate = nil)
        @sqlstate = sqlstate
        super(message)
      end
    end

    ResultSet = Struct.new(:columns, :column_types, :rows, :affected_rows, keyword_init: true)

    module TypeCaster
      module_function

      def cast(raw, oid)
        return nil if raw.nil?

        case oid
        when 16 # bool
          raw == "t" || raw == "true" || raw == "1"
        when 20, 21, 23, 26 # int8, int2, int4, oid
          raw.to_i
        when 700, 701 # float4, float8
          raw.to_f
        when 1700 # numeric
          defined?(BigDecimal) ? BigDecimal(raw) : raw.to_f
        when 17 # bytea
          if raw.start_with?("\\x")
            [raw[2..]].pack("H*")
          else
            raw
          end
        when 114, 3802 # json, jsonb
          JSON.parse(raw)
        when 1114, 1184 # timestamp, timestamptz
          raw
        else
          raw.dup.force_encoding(Encoding::UTF_8)
        end
      end

      def encode_param(val)
        case val
        when nil then nil
        when true then "t"
        when false then "f"
        when Time then val.utc.strftime("%Y-%m-%dT%H:%M:%S.%6NZ")
        when Hash, Array then JSON.generate(val)
        else val.to_s
        end
      end
    end

    # Pure-Ruby PostgreSQL v3.0 wire-protocol client over Railwork::TCPSocket.
    # Supports SSLRequest + start_tls, SCRAM-SHA-256, MD5, Cleartext,
    # Simple Query ('Q'), and Extended Query ('P'/'B'/'D'/'E'/'S').
    class WireClient
      PROTOCOL_V3 = 196_608
      SSL_REQUEST_CODE = 80_877_103

      attr_reader :host, :port, :database, :username, :transaction_status

      def initialize(config = {})
        @host = (config[:host] || config["host"] || "127.0.0.1").to_s
        @port = (config[:port] || config["port"] || 5432).to_i
        @database = (config[:database] || config["database"] || "postgres").to_s
        @username = (config[:username] || config["username"] || config[:user] || config["user"] || "postgres").to_s
        @password = (config[:password] || config["password"] || "").to_s
        @sslmode = (config[:sslmode] || config["sslmode"] || "prefer").to_s
        @socket = nil
        @transaction_status = "I"
        @connected = false
      end

      def connect
        disconnect! if @socket
        @socket = Railwork::TCPSocket.connect(@host, @port, false)
        if @sslmode != "disable"
          negotiate_tls if @sslmode == "require" || @sslmode == "verify-full" || @sslmode == "prefer"
        end
        send_startup
        authenticate!
        @connected = true
        self
      end

      def active?
        return false unless @connected && @socket && !@socket.closed?

        exec_simple("SELECT 1")
        true
      rescue StandardError
        false
      end

      def reconnect!
        disconnect!
        connect
      end

      def disconnect!
        if @socket && !@socket.closed?
          begin
            @socket.write("X\x00\x00\x00\x04")
          rescue StandardError
            nil
          end
          @socket.close
        end
      ensure
        @socket = nil
        @connected = false
      end

      def exec(sql, params = [])
        connect unless @connected && @socket && !@socket.closed?
        if params.nil? || params.empty?
          exec_simple(sql)
        else
          exec_extended(sql, params)
        end
      end

      def exec_simple(sql)
        connect unless @connected && @socket && !@socket.closed?
        send_backend_message("Q", "#{sql.encode('UTF-8')}\x00")
        read_query_responses
      end

      def exec_extended(sql, params)
        connect unless @connected && @socket && !@socket.closed?
        stmt = ""
        portal = ""
        sql_bytes = sql.to_s.encode("UTF-8")

        # Parse: name\0 + query\0 + param_count(i16=0)
        parse_body = +"#{stmt}\x00#{sql_bytes}\x00\x00\x00"
        # Bind: portal\0 + stmt\0 + fmt_count(i16=0) + param_count(i16) + params + res_fmt_count(i16=0)
        bind_body = +"#{portal}\x00#{stmt}\x00\x00\x00"
        bind_body << [params.length].pack("n")
        params.each do |p|
          encoded = TypeCaster.encode_param(p)
          if encoded.nil?
            bind_body << [-1].pack("N")
          else
            b = encoded.b
            bind_body << [b.bytesize].pack("N") << b
          end
        end
        bind_body << [0].pack("n")

        # Describe portal 'P' + portal\0
        desc_body = +"P#{portal}\x00"
        # Execute portal\0 + max_rows(i32=0 = unlimited)
        exec_body = +"#{portal}\x00\x00\x00\x00\x00"

        wire = +""
        wire << frame("P", parse_body)
        wire << frame("B", bind_body)
        wire << frame("D", desc_body)
        wire << frame("E", exec_body)
        wire << frame("S", "")
        @socket.write(wire)

        read_query_responses
      end

      private

      def negotiate_tls
        @socket.write([8, SSL_REQUEST_CODE].pack("N2"))
        reply = @socket.read_exact(1)
        if reply == "S"
          @socket.start_tls(@host)
        elsif @sslmode == "require" || @sslmode == "verify-full"
          raise Error, "PostgreSQL server refused TLS (sslmode=#{@sslmode})"
        end
      end

      def send_startup
        kv = +"user\x00#{@username}\x00database\x00#{@database}\x00client_encoding\x00UTF8\x00\x00"
        pkt = [4 + 4 + kv.bytesize, PROTOCOL_V3].pack("N2") + kv
        @socket.write(pkt)
      end

      def frame(type, payload)
        b = payload.b
        "#{type}#{[4 + b.bytesize].pack('N')}#{b}"
      end

      def send_backend_message(type, payload)
        @socket.write(frame(type, payload))
      end

      def read_message
        hdr = @socket.read_exact(5)
        type = hdr.byteslice(0, 1)
        len = hdr.byteslice(1, 4).unpack1("N")
        body = len > 4 ? @socket.read_exact(len - 4) : "".b
        [type, body]
      end

      def authenticate!
        scram_state = nil
        loop do
          type, body = read_message
          case type
          when "R"
            auth_code = body.byteslice(0, 4).unpack1("N")
            case auth_code
            when 0 # AuthenticationOk
              next
            when 3 # CleartextPassword
              send_backend_message("p", "#{@password}\x00")
            when 5 # MD5Password
              salt = body.byteslice(4, 4)
              inner = OpenSSL::Digest::MD5.hexdigest("#{@password}#{@username}")
              outer = "md5" + OpenSSL::Digest::MD5.hexdigest("#{inner}#{salt}")
              send_backend_message("p", "#{outer}\x00")
            when 10 # AuthenticationSASL
              mechs = body.byteslice(4..).split("\x00").reject(&:empty?)
              raise Error, "Unsupported SASL mechanisms: #{mechs.join(', ')}" unless mechs.include?("SCRAM-SHA-256")

              scram_state = ScramClient.new(@username, @password)
              first = scram_state.client_first_message
              mech_b = "SCRAM-SHA-256\x00".b
              resp_b = first.b
              send_backend_message("p", mech_b + [resp_b.bytesize].pack("N") + resp_b)
            when 11 # AuthenticationSASLContinue
              server_first = body.byteslice(4..)
              client_final = scram_state.process_server_first(server_first)
              send_backend_message("p", client_final.b)
            when 12 # AuthenticationSASLFinal
              scram_state.verify_server_final(body.byteslice(4..))
            else
              raise Error, "Unsupported PostgreSQL auth method: #{auth_code}"
            end
          when "S", "K"
            # ParameterStatus / BackendKeyData
            next
          when "N"
            next
          when "E"
            raise parse_error(body)
          when "Z"
            @transaction_status = body.byteslice(0, 1)
            break
          end
        end
      end

      def read_query_responses
        columns = []
        oids = []
        rows = []
        affected = 0
        pending_err = nil

        loop do
          type, body = read_message
          case type
          when "1", "2", "n", "N", "S", "t"
            # ParseComplete, BindComplete, NoData, NoticeResponse, ParameterStatus, ParameterDescription
            next
          when "T" # RowDescription
            count = body.byteslice(0, 2).unpack1("n")
            pos = 2
            columns = []
            oids = []
            count.times do
              nul = body.index("\x00", pos)
              col_name = body.byteslice(pos, nul - pos).force_encoding(Encoding::UTF_8)
              pos = nul + 1
              # table_oid(4) + col_attr(2) + type_oid(4) + type_size(2) + type_mod(4) + fmt(2) = 18 bytes
              type_oid = body.byteslice(pos + 6, 4).unpack1("N")
              pos += 18
              columns << col_name
              oids << type_oid
            end
          when "D" # DataRow
            count = body.byteslice(0, 2).unpack1("n")
            pos = 2
            row = Array.new(count)
            count.times do |i|
              flen = body.byteslice(pos, 4).unpack1("N")
              pos += 4
              if flen == 0xFFFF_FFFF
                row[i] = nil
              else
                raw = body.byteslice(pos, flen)
                pos += flen
                row[i] = TypeCaster.cast(raw, oids[i])
              end
            end
            rows << row
          when "C" # CommandComplete
            tag = body.delete("\x00")
            parts = tag.split(" ")
            affected = parts.last.to_i if parts.last&.match?(/\A\d+\z/)
          when "I" # EmptyQueryResponse
            next
          when "E"
            pending_err ||= parse_error(body)
          when "Z" # ReadyForQuery
            @transaction_status = body.byteslice(0, 1)
            break
          end
        end

        raise pending_err if pending_err

        ResultSet.new(columns: columns, column_types: oids, rows: rows, affected_rows: affected)
      end

      def parse_error(body)
        fields = {}
        pos = 0
        while pos < body.bytesize
          code = body.byteslice(pos, 1)
          break if code == "\x00"

          pos += 1
          nul = body.index("\x00", pos) || body.bytesize
          fields[code] = body.byteslice(pos, nul - pos).force_encoding(Encoding::UTF_8)
          pos = nul + 1
        end
        Error.new(fields["M"] || "PostgreSQL error", fields["C"])
      end

      # RFC 5802 / 7677 SCRAM-SHA-256 client over OpenSSL primitives.
      class ScramClient
        def initialize(username, password)
          @username = username.to_s
          @password = password.to_s
          @nonce = Base64.strict_encode64(OpenSSL::Random.random_bytes(18))
          @client_first_bare = nil
          @server_signature = nil
        end

        def client_first_message
          safe_user = @username.gsub("=", "=3D").gsub(",", "=2C")
          @client_first_bare = "n=#{safe_user},r=#{@nonce}"
          "n,,#{@client_first_bare}"
        end

        def process_server_first(server_first)
          attrs = parse_attrs(server_first)
          server_nonce = attrs["r"] || raise(Error, "SCRAM missing server nonce")
          raise Error, "SCRAM server nonce prefix mismatch" unless server_nonce.start_with?(@nonce)

          salt = Base64.strict_decode64(attrs["s"] || raise(Error, "SCRAM missing salt"))
          iterations = (attrs["i"] || raise(Error, "SCRAM missing iterations")).to_i

          salted_pw = OpenSSL::PKCS5.pbkdf2_hmac(@password, salt, iterations, 32, "SHA256")
          client_key = OpenSSL::HMAC.digest("SHA256", salted_pw, "Client Key")
          stored_key = OpenSSL::Digest::SHA256.digest(client_key)
          server_key = OpenSSL::HMAC.digest("SHA256", salted_pw, "Server Key")

          without_proof = "c=biws,r=#{server_nonce}"
          auth_msg = "#{@client_first_bare},#{server_first},#{without_proof}"

          client_sig = OpenSSL::HMAC.digest("SHA256", stored_key, auth_msg)
          client_proof = client_key.bytes.zip(client_sig.bytes).map { |a, b| (a ^ b).chr }.join
          @server_signature = Base64.strict_encode64(OpenSSL::HMAC.digest("SHA256", server_key, auth_msg))

          "#{without_proof},p=#{Base64.strict_encode64(client_proof)}"
        end

        def verify_server_final(server_final)
          attrs = parse_attrs(server_final)
          raise Error, "SCRAM auth rejected: #{attrs['e']}" if attrs["e"]
          raise Error, "SCRAM server signature mismatch" unless attrs["v"] == @server_signature

          true
        end

        private

        def parse_attrs(str)
          str.split(",").each_with_object({}) do |part, h|
            k, v = part.split("=", 2)
            h[k] = v
          end
        end
      end
    end

    # HTTPS SQL proxy fallback (compatible with Neon Serverless HTTP & Vercel Edge).
    class HttpProxyClient
      def initialize(config = {})
        @endpoint = (config[:http_endpoint] || config["http_endpoint"] || config[:url] || config["url"]).to_s
        @headers = {
          "content-type" => "application/json",
          "accept" => "application/json",
        }
        conn_str = config[:connection_string] || config["connection_string"]
        @headers["neon-connection-string"] = conn_str.to_s if conn_str && !conn_str.to_s.empty?
        token = config[:auth_token] || config["auth_token"]
        @headers["authorization"] = "Bearer #{token}" if token && !token.to_s.empty?
      end

      def connect = self
      def active? = !@endpoint.empty?
      def reconnect! = self
      def disconnect! = nil
      def transaction_status = "I"

      def exec(sql, params = [])
        payload = JSON.generate({
          "query" => sql,
          "params" => params.map { |p| TypeCaster.encode_param(p) },
        })
        hdrs = @headers.map { |k, v| [k, v] }
        status, _resp_h, body = Railwork::HTTP.fetch("POST", @endpoint, hdrs, payload)
        raise Error, "HTTP SQL proxy returned #{status}: #{body}" unless status.between?(200, 299)

        data = JSON.parse(body)
        fields = Array(data["fields"])
        columns = fields.map { |f| f.is_a?(Hash) ? f["name"].to_s : f.to_s }
        oids = fields.map { |f| f.is_a?(Hash) ? (f["dataTypeID"] || 25).to_i : 25 }
        raw_rows = Array(data["rows"])
        rows = raw_rows.map do |r|
          if r.is_a?(Hash)
            columns.each_with_index.map { |c, idx| TypeCaster.cast(r[c]&.to_s, oids[idx]) }
          else
            Array(r).each_with_index.map { |v, idx| v.nil? ? nil : TypeCaster.cast(v.to_s, oids[idx]) }
          end
        end
        ResultSet.new(columns: columns, column_types: oids, rows: rows, affected_rows: (data["rowCount"] || rows.length).to_i)
      end

      def exec_simple(sql) = exec(sql, [])
    end
  end
end

if defined?(ActiveRecord::ConnectionAdapters::AbstractAdapter)
  module ActiveRecord
    module ConnectionAdapters
      class RailworkPostgresqlAdapter < AbstractAdapter
        ADAPTER_NAME = "PostgreSQL"

        NATIVE_DATABASE_TYPES = {
          primary_key: "bigserial primary key",
          string: { name: "character varying" },
          text: { name: "text" },
          integer: { name: "integer", limit: 4 },
          bigint: { name: "bigint" },
          float: { name: "double precision" },
          decimal: { name: "decimal" },
          datetime: { name: "timestamp(6)" },
          timestamp: { name: "timestamp(6)" },
          time: { name: "time" },
          date: { name: "date" },
          binary: { name: "bytea" },
          boolean: { name: "boolean" },
          json: { name: "json" },
          jsonb: { name: "jsonb" },
          uuid: { name: "uuid" },
        }.freeze

        class << self
          def new_client(config)
            transport = (config[:transport] || config["transport"]).to_s
            if transport == "http" || config[:http_endpoint] || config["http_endpoint"]
              Railwork::Postgres::HttpProxyClient.new(config)
            else
              Railwork::Postgres::WireClient.new(config)
            end
          end
        end

        def initialize(...)
          super
          @raw_connection = nil
          @statements = {}
        end

        def adapter_name
          ADAPTER_NAME
        end

        def native_database_types
          NATIVE_DATABASE_TYPES
        end

        def supports_ddl_transactions? = true
        def supports_savepoints? = true
        def supports_insert_returning? = true
        def use_insert_returning? = true
        def supports_json? = true
        def supports_explain? = true
        def prepared_statements = true

        def active?
          @lock.synchronize { @raw_connection&.active? || false }
        end

        def disconnect!
          @lock.synchronize do
            super
            @raw_connection&.disconnect!
            @raw_connection = nil
          end
        end

        def quote_column_name(name)
          %("#{name.to_s.gsub('"', '""')}")
        end

        def quote_table_name(name)
          name.to_s.split(".").map { |part| quote_column_name(part) }.join(".")
        end

        def quote_string(s)
          s.to_s.gsub("\\", "\\\\").gsub("'", "''")
        end

        def sql_for_insert(sql, pk, binds, returning)
          if returning
            sql = "#{sql} RETURNING #{quote_column_name(returning)}" unless sql.match?(/\bRETURNING\b/i)
          elsif pk
            sql = "#{sql} RETURNING #{quote_column_name(pk)}" unless sql.match?(/\bRETURNING\b/i)
          end
          [sql, binds]
        end

        def begin_db_transaction
          internal_execute("BEGIN", "TRANSACTION", allow_retry: true, materialize_transactions: false)
        end

        def commit_db_transaction
          internal_execute("COMMIT", "TRANSACTION", allow_retry: false, materialize_transactions: false)
        end

        def exec_rollback_db_transaction
          internal_execute("ROLLBACK", "TRANSACTION", allow_retry: false, materialize_transactions: false)
        end

        def create_savepoint(name = current_savepoint_name)
          internal_execute("SAVEPOINT #{quote_column_name(name)}", "TRANSACTION", allow_retry: false)
        end

        def release_savepoint(name = current_savepoint_name)
          internal_execute("RELEASE SAVEPOINT #{quote_column_name(name)}", "TRANSACTION", allow_retry: false)
        end

        def exec_rollback_to_savepoint(name = current_savepoint_name)
          internal_execute("ROLLBACK TO SAVEPOINT #{quote_column_name(name)}", "TRANSACTION", allow_retry: false)
        end

        def tables
          exec_query(
            "SELECT tablename FROM pg_tables WHERE schemaname = current_schema()",
            "SCHEMA"
          ).rows.flatten
        end

        def views
          exec_query(
            "SELECT viewname FROM pg_views WHERE schemaname = current_schema()",
            "SCHEMA"
          ).rows.flatten
        end

        def data_sources
          tables + views
        end

        def primary_keys(table_name)
          sql = <<~SQL
            SELECT a.attname
            FROM pg_index i
            JOIN pg_attribute a ON a.attrelid = i.indrelid AND a.attnum = ANY(i.indkey)
            WHERE i.indrelid = '#{quote_string(table_name)}'::regclass AND i.indisprimary
            ORDER BY array_position(i.indkey, a.attnum)
          SQL
          exec_query(sql, "SCHEMA").rows.flatten
        end

        def column_definitions(table_name)
          sql = <<~SQL
            SELECT a.attname, format_type(a.atttypid, a.atttypmod),
                   pg_get_expr(d.adbin, d.adrelid), a.attnotnull, a.atttypid
            FROM pg_attribute a
            LEFT JOIN pg_attrdef d ON a.attrelid = d.adrelid AND a.attnum = d.adnum
            WHERE a.attrelid = '#{quote_string(table_name)}'::regclass
              AND a.attnum > 0 AND NOT a.attisdropped
            ORDER BY a.attnum
          SQL
          exec_query(sql, "SCHEMA").rows
        end

        def new_column_from_field(table_name, field, _definitions)
          name, sql_type, default_expr, notnull, _oid = field
          type_metadata = fetch_type_metadata(sql_type)
          default_val = default_expr&.start_with?("nextval(") ? nil : default_expr
          Column.new(name, type_metadata, default_val, !notnull)
        end

        def indexes(table_name)
          []
        end

        private

        def connect
          @raw_connection = self.class.new_client(@config).connect
        end

        def reconnect
          if @raw_connection
            @raw_connection.reconnect!
          else
            connect
          end
        end

        def perform_query(raw_connection, sql, binds, type_casted_binds, prepare:, notification_payload:, batch:)
          result = if batch
                     raw_connection.exec_simple(sql)
                   else
                     raw_connection.exec(sql, type_casted_binds)
                   end
          verified!
          notification_payload[:row_count] = result.rows.length
          result
        end

        def cast_result(raw_result)
          ActiveRecord::Result.new(raw_result.columns, raw_result.rows)
        end

        def affected_rows(raw_result)
          raw_result.affected_rows
        end

        def translate_exception(exception, message:, sql:, binds:)
          if exception.is_a?(Railwork::Postgres::Error)
            case exception.sqlstate
            when "23505"
              return ActiveRecord::RecordNotUnique.new(message, sql: sql, binds: binds, connection_pool: @pool)
            when "23503"
              return ActiveRecord::InvalidForeignKey.new(message, sql: sql, binds: binds, connection_pool: @pool)
            when "23502"
              return ActiveRecord::NotNullViolation.new(message, sql: sql, binds: binds, connection_pool: @pool)
            when "40P01"
              return ActiveRecord::Deadlocked.new(message, sql: sql, binds: binds, connection_pool: @pool)
            end
          end
          super
        end
      end

      register("railwork_postgresql", "ActiveRecord::ConnectionAdapters::RailworkPostgresqlAdapter", "active_record/connection_adapters/railwork_postgresql_adapter")
    end
  end
end
