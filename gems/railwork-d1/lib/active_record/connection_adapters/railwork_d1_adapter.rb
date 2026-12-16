# frozen_string_literal: true

require "railwork/abi_generated"

module Railwork
  D1BatchIsolationError = Class.new(defined?(ActiveRecord::TransactionIsolationError) ? ActiveRecord::TransactionIsolationError : StandardError)

  module D1
    class Error < StandardError; end

    Result = Struct.new(:changes, :last_row_id, :columns, :rows, keyword_init: true)
  end
end

if defined?(ActiveRecord::ConnectionAdapters::AbstractAdapter)
  module ActiveRecord
    module ConnectionAdapters
      class RailworkD1Adapter < AbstractAdapter
        ADAPTER_NAME = "SQLite"
        READ_QUERY = AbstractAdapter.build_read_query_regexp(:pragma)
        private_constant :READ_QUERY
        DDL_PATTERN = /\A\s*(?:CREATE|ALTER|DROP)\b/i
        private_constant :DDL_PATTERN

        NATIVE_DATABASE_TYPES = {
          primary_key: "integer PRIMARY KEY AUTOINCREMENT NOT NULL",
          string: { name: "varchar" },
          text: { name: "text" },
          integer: { name: "integer" },
          float: { name: "float" },
          decimal: { name: "decimal" },
          datetime: { name: "datetime" },
          time: { name: "time" },
          date: { name: "date" },
          binary: { name: "blob" },
          boolean: { name: "boolean" },
          json: { name: "json" },
        }.freeze

        class << self
          def new_client(_config)
            Railwork::D1
          end
        end

        def initialize(...)
          super
          @tx_buffer = nil
          @last_affected_rows = 0
          @last_inserted_id = 0
          @d1_mode = nil
        end

        def adapter_name
          ADAPTER_NAME
        end

        def native_database_types
          NATIVE_DATABASE_TYPES
        end

        def supports_ddl_transactions? = true
        def supports_savepoints? = false
        def supports_insert_returning? = true
        def use_insert_returning? = true
        def supports_json? = true
        def prepared_statements = false

        def active?
          Railwork::D1.respond_to?(:exec_frame)
        end

        def disconnect!
          @lock.synchronize do
            super
            @raw_connection = nil
          end
        end

        def write_query?(sql)
          !READ_QUERY.match?(sql)
        rescue ArgumentError
          !READ_QUERY.match?(sql.b)
        end

        def quote_column_name(name)
          %("#{name.to_s.gsub('"', '""')}")
        end

        def quote_table_name(name)
          name.to_s.split(".").map { |part| quote_column_name(part) }.join(".")
        end

        def quote_string(s)
          s.to_s.gsub("'", "''")
        end

        def quoted_true = "1"
        def unquoted_true = 1
        def quoted_false = "0"
        def unquoted_false = 0

        def execute(sql, name = nil, allow_retry: false)
          @d1_mode = 2
          result = internal_execute(sql, name, allow_retry: allow_retry)
          reclaim_ddl_memory(sql)
          result
        ensure
          @d1_mode = nil
        end

        def exec_query(sql, ...)
          result = super
          reclaim_ddl_memory(sql)
          result
        end

        def last_inserted_id(result)
          result.rows.empty? ? @last_inserted_id : super
        end

        def begin_db_transaction
          if @tx_buffer
            raise Railwork::D1BatchIsolationError, "D1 does not support nested transactions with buffered writes"
          end

          @tx_buffer = []
        end

        def commit_db_transaction
          statements = @tx_buffer || []
          @tx_buffer = nil
          return if statements.empty?

          result = d1_exec(3, statements)
          @last_affected_rows = result.changes
          @last_inserted_id = result.last_row_id
          result
        ensure
          @tx_buffer = nil
        end

        def rollback_db_transaction
          @tx_buffer = nil
        end
        alias exec_rollback_db_transaction rollback_db_transaction

        def tables
          exec_query(
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
            "SCHEMA"
          ).rows.flatten
        end

        def table_exists?(table_name)
          exec_query(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ? LIMIT 1",
            "SCHEMA",
            [table_name.to_s]
          ).rows.any?
        end

        def columns(table_name)
          exec_query("PRAGMA table_info(#{quote_table_name(table_name)})", "SCHEMA").rows.map do |row|
            Column.new(row[1], fetch_type_metadata(row[2].to_s), row[4], row[3].to_i.zero?)
          end
        end

        def schema_migrations
          ActiveRecord::SchemaMigration.new(@pool)
        end

        def internal_metadata
          ActiveRecord::InternalMetadata.new(@pool)
        end

        private

        def connect
          @raw_connection = self.class.new_client(@config)
        end

        def reconnect
          connect
        end

        def perform_query(_raw_connection, sql, _binds, type_casted_binds, prepare:, notification_payload:, batch:)
          result = if @tx_buffer
                     if write_query?(sql)
                       @tx_buffer << [sql, type_casted_binds]
                       Railwork::D1::Result.new(changes: 0, last_row_id: 0, columns: [], rows: [])
                     else
                       if @tx_buffer.any?
                         raise Railwork::D1BatchIsolationError, "D1 cannot read uncommitted buffered writes"
                       end
                       d1_exec(1, [[sql, type_casted_binds]])
                     end
                   else
                     d1_exec(@d1_mode || 1, [[sql, type_casted_binds]])
                   end
          @last_affected_rows = result.changes
          @last_inserted_id = result.last_row_id
          verified!
          notification_payload[:row_count] = result.rows.length
          result
        end

        def cast_result(raw_result)
          ActiveRecord::Result.new(raw_result.columns, raw_result.rows)
        end

        def affected_rows(raw_result)
          raw_result.respond_to?(:changes) ? raw_result.changes : @last_affected_rows
        end

        def d1_exec(mode, statements)
          response = Railwork::D1.exec_frame(encode_frame(mode, statements))
          raise Railwork::D1::Error, "host_d1_exec returned an empty response" if response.nil?

          decode_frame(response)
        end

        def reclaim_ddl_memory(sql)
          GC.start(full_mark: true, immediate_sweep: true) if DDL_PATTERN.match?(sql.to_s)
        end

        def encode_frame(mode, statements)
          binding_name = (@config[:binding] || @config["binding"] || "DB").to_s.encode(Encoding::UTF_8).b
          frame = +"".b
          request = Railwork::ABI::D1_EXEC_REQUEST_FRAME
          statement = Railwork::ABI::D1_STATEMENT
          cell = Railwork::ABI::D1_CELL
          frame << [binding_name.bytesize].pack(request[:binding][1]) << binding_name
          frame << [mode, statements.length].pack(request[:mode][1] + request[:statements][1])
          statements.each do |sql, params|
            sql_bytes = sql.to_s.encode(Encoding::UTF_8).b
            frame << [sql_bytes.bytesize].pack(statement[:sql][1]) << sql_bytes
            frame << [params.length].pack(statement[:params][1])
            params.each do |value|
              tag, bytes = encode_param(value)
              frame << [tag, bytes.bytesize].pack(cell[:tag][1] + cell[:payload][1]) << bytes
            end
          end
          frame
        end

        def encode_param(value)
          case value
          when nil
            [0, "".b]
          when Integer
            [1, [value].pack(Railwork::ABI::D1_CELL[:integer_value][1])]
          when Float
            [2, [value].pack(Railwork::ABI::D1_CELL[:float_value][1])]
          when String
            value.encoding == Encoding::ASCII_8BIT ? [4, value.b] : [3, value.encode(Encoding::UTF_8).b]
          else
            [3, value.to_s.encode(Encoding::UTF_8).b]
          end
        end

        def decode_frame(frame)
          pos = 0
          take = lambda do |length|
            raise Railwork::D1::Error, "truncated D1 response frame" if pos + length > frame.bytesize

            bytes = frame.byteslice(pos, length)
            pos += length
            bytes
          end
          response = Railwork::ABI::D1_EXEC_RESPONSE_FRAME
          cell = Railwork::ABI::D1_CELL
          read = ->((width, directive)) { take.call(width).unpack1(directive) }

          unless read.call(response[:ok]) == 1
            message = take.call(read.call(response[:error])).force_encoding(Encoding::UTF_8)
            raise Railwork::D1::Error, message
          end

          changes = read.call(response[:changes])
          last_row_id = read.call(response[:last_row_id])
          count = read.call(response[:columns])
          name = Railwork::ABI::D1_COLUMN[:name]
          raise Railwork::D1::Error, "invalid D1 column count" if count > (frame.bytesize - pos) / name[0]
          columns = Array.new(count) { take.call(read.call(name)).force_encoding(Encoding::UTF_8) }
          row_count = read.call(response[:rows])
          if row_count > 0 && (count == 0 || row_count > (frame.bytesize - pos) / (count * (cell[:tag][0] + cell[:payload][0])))
            raise Railwork::D1::Error, "invalid D1 row count"
          end
          rows = Array.new(row_count) do
            Array.new(columns.length) do
              tag = read.call(cell[:tag])
              bytes = take.call(read.call(cell[:payload]))
              case tag
              when 0 then nil
              when 1 then bytes.unpack1(cell[:integer_value][1])
              when 2 then bytes.unpack1(cell[:float_value][1])
              when 3 then bytes.force_encoding(Encoding::UTF_8)
              when 4 then bytes.b
              else
                raise Railwork::D1::Error, "unknown D1 value type tag #{tag}"
              end
            end
          end
          raise Railwork::D1::Error, "trailing D1 response frame" unless pos == frame.bytesize
          Railwork::D1::Result.new(changes: changes, last_row_id: last_row_id, columns: columns, rows: rows)
        end
      end
    end
  end
end
