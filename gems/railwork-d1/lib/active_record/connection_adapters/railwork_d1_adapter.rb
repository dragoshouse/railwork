# frozen_string_literal: true

require "railwork/d1"

module Railwork
  D1BatchIsolationError = Class.new(defined?(ActiveRecord::TransactionIsolationError) ? ActiveRecord::TransactionIsolationError : StandardError)

end

if defined?(ActiveRecord::ConnectionAdapters::AbstractAdapter)
  module ActiveRecord
    module ConnectionAdapters
      class RailworkD1Adapter < AbstractAdapter
        include Railwork::D1::Wire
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
          @d1_mode = 9
          result = internal_execute(sql, name, allow_retry: false)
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

          result = d1_exec(10, statements)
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
                       d1_exec(8, [[sql, type_casted_binds]])
                     end
                   else
                     d1_exec(@d1_mode || 8, [[sql, type_casted_binds]])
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
          if response.nil?
            raise Railwork::D1.build_error(:outcome_unknown, :protocol, code: "d1.outcome_unknown.empty_response")
          end

          expected_meta = mode >= 8 ? statements.length : nil
          decode_frame(response, expected_metadata: expected_meta, expect_batch_rowsets: mode == 11)
        end

        def reclaim_ddl_memory(sql)
          GC.start(full_mark: true, immediate_sweep: true) if DDL_PATTERN.match?(sql.to_s)
        end

        def d1_binding = (@config[:binding] || @config["binding"] || "DB").to_s
      end
    end
  end
end
