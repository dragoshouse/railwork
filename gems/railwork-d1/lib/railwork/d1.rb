# frozen_string_literal: true

require "railwork/abi_generated"
require "json"

module Railwork
  module D1
    PHASE_MAP = {
      1 => :before_dispatch,
      2 => :confirmed_rollback,
      3 => :outcome_unknown,
      4 => :result_unavailable,
    }.freeze

    CAUSE_MAP = {
      1 => :binding,
      2 => :validation,
      3 => :precision,
      4 => :constraint,
      5 => :result_limit,
      6 => :protocol,
      7 => :provider,
      8 => :cancelled,
      9 => :unknown,
    }.freeze

    class Error < StandardError
      attr_reader :phase, :cause_category, :code

      def initialize(message = nil, phase: :before_dispatch, cause_category: :unknown, code: nil)
        @phase = phase
        @cause_category = cause_category
        @code = (code || "d1.#{phase}.#{cause_category}").freeze
        super(message)
      end

      def before_dispatch? = @phase == :before_dispatch
      def confirmed_rollback? = @phase == :confirmed_rollback
      def outcome_unknown? = @phase == :outcome_unknown
      def result_unavailable? = @phase == :result_unavailable
      # A provider acknowledgement proves execution, not a particular durable write.
      def execution_confirmed? = result_unavailable?

      # Deprecated: returns nil (not established), even for acknowledged execution.
      # Use execution_confirmed? for the execution phase and reconcile your own receipt for writes.
      def write_committed? = nil
      def safe_to_retry? = @phase == :before_dispatch || @phase == :confirmed_rollback

      def inspect
        "#<#{self.class} code=#{@code} phase=#{@phase} cause=#{@cause_category}>"
      end
    end

    class ValidationError < Error
      def initialize(message = "D1 request failed pre-dispatch validation", phase: :before_dispatch, cause_category: :validation, code: nil)
        super
      end
    end

    class EncodingError < ValidationError
      def initialize(message = "invalid UTF-8 sequence for D1 text", phase: :before_dispatch, cause_category: :validation, code: "d1.before_dispatch.invalid_utf8")
        super
      end
    end

    class BindingError < Error
      def initialize(message = "D1 binding is not configured", phase: :before_dispatch, cause_category: :binding, code: "d1.before_dispatch.binding")
        super
      end
    end

    class PrecisionError < Error
      def initialize(message = "D1 parameter exceeds safe JavaScript numeric precision; use exact text", phase: :before_dispatch, cause_category: :precision, code: "d1.before_dispatch.precision")
        super
      end
    end

    class RollbackError < Error
      def initialize(message = "D1 statement or batch was rolled back by the database", phase: :confirmed_rollback, cause_category: :constraint, code: nil)
        super
      end
    end

    class OutcomeUnknown < Error
      def initialize(message = "D1 execution failed with unknown write outcome; verify state before retrying", phase: :outcome_unknown, cause_category: :provider, code: nil)
        super
      end
    end

    class ResultUnavailable < Error
      def initialize(message = "D1 execution succeeded, but the result is unavailable", phase: :result_unavailable, cause_category: :protocol, code: nil)
        super
      end
    end

    SAFE_MESSAGES = {
      [:before_dispatch, :binding] => "D1 binding is not configured",
      [:before_dispatch, :validation] => "D1 request failed pre-dispatch validation",
      [:before_dispatch, :precision] => "D1 parameter exceeds safe JavaScript numeric precision; use exact text",
      [:before_dispatch, :result_limit] => "D1 request exceeds configured size limit",
      [:before_dispatch, :protocol] => "D1 request frame is invalid or unsupported",
      [:confirmed_rollback, :constraint] => "D1 statement or batch was rolled back by the database",
      [:confirmed_rollback, :provider] => "D1 statement or batch was rolled back by the database",
      [:outcome_unknown, :protocol] => "D1 execution returned an invalid response; verify state before retrying",
      [:outcome_unknown, :provider] => "D1 execution failed with unknown write outcome; verify state before retrying",
      [:outcome_unknown, :cancelled] => "D1 execution was cancelled after dispatch with unknown write outcome",
      [:result_unavailable, :precision] => "D1 execution succeeded, but the result contains an unrepresentable number",
      [:result_unavailable, :result_limit] => "D1 execution succeeded, but the result exceeds the configured size limit",
      [:result_unavailable, :protocol] => "D1 execution succeeded, but the result could not be encoded",
    }.freeze

    def self.build_error(phase, cause, code: nil)
      msg = SAFE_MESSAGES.fetch([phase, cause]) { "D1 operation failed (#{phase}/#{cause})" }
      safe_code = (code.is_a?(String) && /\Ad1\.[a-z_]+\.[a-z_]+\z/.match?(code)) ? code : "d1.#{phase}.#{cause}"
      klass = case phase
              when :confirmed_rollback then RollbackError
              when :outcome_unknown then OutcomeUnknown
              when :result_unavailable then ResultUnavailable
              else
                case cause
                when :binding then BindingError
                when :precision then PrecisionError
                when :validation then ValidationError
                else Error
                end
              end
      klass.new(msg, phase: phase, cause_category: cause, code: safe_code)
    end

    MAX_SAFE_INTEGER = (1 << 53) - 1

    def self.text(value)
      raise TypeError, "expected a String for D1 text" unless value.is_a?(String)

      if value.encoding == Encoding::ASCII_8BIT
        decoded = value.dup.force_encoding(Encoding::UTF_8)
        raise Railwork::D1::EncodingError, "invalid UTF-8 sequence for D1 text" unless decoded.valid_encoding?

        return decoded.freeze
      end
      raise Railwork::D1::EncodingError, "invalid string encoding for D1 text" unless value.valid_encoding?

      value.encode(Encoding::UTF_8).freeze
    rescue ::EncodingError
      raise Railwork::D1::EncodingError, "invalid UTF-8 sequence for D1 text"
    end

    def self.blob(value)
      raise TypeError, "expected a String for D1 blob" unless value.is_a?(String)

      value.b.freeze
    end

    def self.exact_text(value)
      return value.to_s.freeze if value.is_a?(Integer)
      if value.is_a?(String) && /\A[+-]?[0-9]+(?:\.[0-9]+)?\z/.match?(value)
        return value.encode(Encoding::UTF_8).freeze
      end
      raise ArgumentError, "expected an integer or an exact decimal string"
    end

    Result = Struct.new(:changes, :last_row_id, :columns, :rows, :statements, :results, keyword_init: true)
    StatementResult = Struct.new(:columns, :rows, :changes, :last_row_id, :rows_read, :rows_written, :duration_ms, keyword_init: true)

    module Wire
      private

      def encode_frame(mode, statements)
        binding_name = Railwork::D1.text(d1_binding).b
        frame = +"".b
        request = Railwork::ABI::D1_EXEC_REQUEST_FRAME
        statement = Railwork::ABI::D1_STATEMENT
        cell = Railwork::ABI::D1_CELL
        raise ArgumentError, "D1 binding or statement count exceeds frame limits" if binding_name.empty? || binding_name.bytesize > 255 || statements.length > 65_535
        frame << [binding_name.bytesize].pack(request[:binding][1]) << binding_name
        frame << [mode, statements.length].pack(request[:mode][1] + request[:statements][1])
        statements.each do |sql, params|
          sql_bytes = Railwork::D1.text(sql.to_s).b
          frame << [sql_bytes.bytesize].pack(statement[:sql][1]) << sql_bytes
          raise ArgumentError, "D1 parameter count exceeds frame limits" if params.length > 65_535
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
          validate_d1_integer(value)
          [1, [value].pack(Railwork::ABI::D1_CELL[:integer_value][1])]
        when Float
          validate_d1_float(value)
          [2, [value].pack(Railwork::ABI::D1_CELL[:float_value][1])]
        when String
          if value.encoding == Encoding::ASCII_8BIT
            [4, value.b]
          else
            [3, Railwork::D1.text(value).b]
          end
        else
          raise Railwork::D1::PrecisionError, "pass exact decimal text to preserve scale" if defined?(BigDecimal) && value.is_a?(BigDecimal)
          raise TypeError, "unsupported D1 bind type: #{value.class}"
        end
      end

      def validate_d1_integer(value, phase: :before_dispatch)
        unless (-Railwork::D1::MAX_SAFE_INTEGER..Railwork::D1::MAX_SAFE_INTEGER).cover?(value)
          raise Railwork::D1.build_error(phase, :precision)
        end
        value
      end

      def validate_d1_float(value, phase: :before_dispatch)
        if !value.finite? || (value.abs > Railwork::D1::MAX_SAFE_INTEGER && value == value.truncate)
          raise Railwork::D1.build_error(phase, :precision)
        end
        value
      end

      def read_rowset(take, read, frame_bytesize, pos_ref)
        response = Railwork::ABI::D1_EXEC_RESPONSE_FRAME
        cell = Railwork::ABI::D1_CELL
        name = Railwork::ABI::D1_COLUMN[:name]
        count = read.call(response[:columns])
        remaining = frame_bytesize - pos_ref[0]
        if count > remaining / name[0]
          raise Railwork::D1.build_error(:result_unavailable, :protocol)
        end
        columns = Array.new(count) { take.call(read.call(name)).force_encoding(Encoding::UTF_8) }
        columns.each do |col|
          raise Railwork::D1.build_error(:result_unavailable, :protocol) unless col.valid_encoding?
        end
        row_count = read.call(response[:rows])
        remaining = frame_bytesize - pos_ref[0]
        if row_count > 0 && (count == 0 || row_count > remaining / (count * (cell[:tag][0] + cell[:payload][0])))
          raise Railwork::D1.build_error(:result_unavailable, :protocol)
        end
        rows = Array.new(row_count) do
          Array.new(columns.length) do
            tag = read.call(cell[:tag])
            bytes = take.call(read.call(cell[:payload]))
            case tag
            when 0
              raise Railwork::D1.build_error(:result_unavailable, :protocol) unless bytes.empty?
              nil
            when 1
              raise Railwork::D1.build_error(:result_unavailable, :protocol) unless bytes.bytesize == cell[:integer_value][0]
              validate_d1_integer(bytes.unpack1(cell[:integer_value][1]), phase: :result_unavailable)
            when 2
              raise Railwork::D1.build_error(:result_unavailable, :protocol) unless bytes.bytesize == cell[:float_value][0]
              validate_d1_float(bytes.unpack1(cell[:float_value][1]), phase: :result_unavailable)
            when 3
              value = bytes.force_encoding(Encoding::UTF_8)
              raise Railwork::D1.build_error(:result_unavailable, :protocol) unless value.valid_encoding?
              value
            when 4 then bytes.b
            else
              raise Railwork::D1.build_error(:result_unavailable, :protocol)
            end
          end
        end
        [columns, rows]
      end

      def decode_legacy_error(message)
        {
          "RW_D1_BINDING: " => [:before_dispatch, :binding],
          "RW_D1_PRECISION: " => [:before_dispatch, :precision],
          "RW_D1_CONFIRMED_ROLLBACK: " => [:confirmed_rollback, :provider],
          "RW_D1_RESULT_UNAVAILABLE: RW_D1_PRECISION: " => [:result_unavailable, :precision],
          "RW_D1_RESULT_UNAVAILABLE: " => [:result_unavailable, :protocol],
          "RW_D1_OUTCOME_UNKNOWN: " => [:outcome_unknown, :provider],
        }.each do |prefix, (phase, cause)|
          return Railwork::D1.build_error(phase, cause) if message.start_with?(prefix)
        end
        # Unclassified legacy errors after dispatch cannot prove rollback or safety.
        Railwork::D1.build_error(:outcome_unknown, :provider)
      end

      def decode_frame(frame, expected_metadata: nil, expect_batch_rowsets: false)
        pos_ref = [0]
        header_phase = :outcome_unknown
        take = lambda do |length|
          if length < 0 || pos_ref[0] + length > frame.bytesize
            raise Railwork::D1.build_error(header_phase, :protocol)
          end
          bytes = frame.byteslice(pos_ref[0], length)
          pos_ref[0] += length
          bytes
        end
        response = Railwork::ABI::D1_EXEC_RESPONSE_FRAME
        err_spec = Railwork::ABI::D1_STRUCTURED_ERROR_FRAME
        read = ->((width, directive)) { take.call(width).unpack1(directive) }

        status = read.call(response[:ok])
        if status == 2
          phase = PHASE_MAP.fetch(read.call(err_spec[:phase]), :outcome_unknown)
          cause = CAUSE_MAP.fetch(read.call(err_spec[:cause]), :unknown)
          code = take.call(read.call(err_spec[:code])).force_encoding(Encoding::UTF_8)
          _ignored_msg = take.call(read.call(err_spec[:message]))
          raise Railwork::D1.build_error(:outcome_unknown, :protocol) unless pos_ref[0] == frame.bytesize
          raise Railwork::D1.build_error(phase, cause, code: code)
        end

        unless status == 1
          raise Railwork::D1.build_error(:outcome_unknown, :protocol) unless status == 0
          message = take.call(read.call(response[:error])).force_encoding(Encoding::UTF_8)
          raise decode_legacy_error(message)
        end

        # Execution reported success; any decoding failure from here on is result_unavailable.
        header_phase = :result_unavailable
        changes = read.call(response[:changes])
        last_row_id = validate_d1_integer(read.call(response[:last_row_id]), phase: :result_unavailable)
        columns, rows = read_rowset(take, read, frame.bytesize, pos_ref)

        statements = nil
        if expected_metadata
          size = read.call(Railwork::ABI::D1_RESULT_METADATA[:statements])
          statements = JSON.parse(take.call(size))
          unless statements.is_a?(Array) && statements.length == expected_metadata && statements.all? { |entry| entry.is_a?(Hash) }
            raise Railwork::D1.build_error(:result_unavailable, :protocol)
          end
        end

        batch_results = nil
        if expect_batch_rowsets
          rs_count = read.call(Railwork::ABI::D1_BATCH_ROWSETS[:rowsets])
          unless expected_metadata.nil? || rs_count == expected_metadata
            raise Railwork::D1.build_error(:result_unavailable, :protocol)
          end
          batch_results = Array.new(rs_count) do |idx|
            rs_cols, rs_rows = read_rowset(take, read, frame.bytesize, pos_ref)
            meta = statements ? statements[idx] : {}
            StatementResult.new(
              columns: rs_cols,
              rows: rs_rows,
              changes: meta["changes"],
              last_row_id: meta["last_row_id"],
              rows_read: meta["rows_read"],
              rows_written: meta["rows_written"],
              duration_ms: meta["duration_ms"],
            )
          end
        end

        raise Railwork::D1.build_error(:result_unavailable, :protocol) unless pos_ref[0] == frame.bytesize
        Railwork::D1::Result.new(
          changes: changes,
          last_row_id: last_row_id,
          columns: columns,
          rows: rows,
          statements: statements,
          results: batch_results,
        )
      rescue JSON::ParserError
        raise Railwork::D1.build_error(:result_unavailable, :protocol)
      end
    end

    class Client
      include Wire
      attr_reader :binding

      def initialize(binding = "DB")
        unless binding.is_a?(String) && /\A[A-Za-z_][A-Za-z0-9_]{0,254}\z/.match?(binding)
          raise ArgumentError, "invalid D1 binding name"
        end
        @binding = binding.dup.freeze
        freeze
      end

      def prepare(sql)
        Statement.new(self, sql, [])
      end

      def query(sql, *params)
        execute_statements(8, [prepare(sql).bind(*params)], expect_batch_rowsets: false)
      end

      def execute(sql, *params)
        execute_statements(9, [prepare(sql).bind(*params)], expect_batch_rowsets: false)
      end

      def batch(*statements, results: false)
        mode = results ? 11 : 10
        execute_statements(mode, statements, expect_batch_rowsets: results)
      end

      def batch_results(*statements)
        batch(*statements, results: true)
      end

      private

      def d1_binding = binding

      def execute_statements(mode, statements, expect_batch_rowsets: false)
        if statements.empty? || !statements.all? { |s| s.is_a?(Statement) && s.binding == binding }
          raise ArgumentError, "D1 batch requires statements from one binding"
        end
        frame = encode_frame(mode, statements.map { |s| [s.sql, s.params] })
        response = Railwork::D1.exec_frame(frame)
        raise Railwork::D1.build_error(:outcome_unknown, :protocol, code: "d1.outcome_unknown.empty_response") if response.nil?
        decode_frame(response, expected_metadata: statements.length, expect_batch_rowsets: expect_batch_rowsets)
      end
    end

    class Statement
      attr_reader :binding, :sql, :params

      def initialize(client, sql, params)
        raise ArgumentError, "SQL must be a nonempty String" unless sql.is_a?(String) && !sql.strip.empty?
        @client = client
        @binding = client.binding
        @sql = sql.dup.freeze
        @params = params.map { |v| v.is_a?(String) ? v.dup.freeze : v }.freeze
        freeze
      end

      def bind(*params)
        self.class.new(@client, sql, params)
      end

      def all
        @client.query(sql, *params)
      end

      def run
        @client.execute(sql, *params)
      end
    end

    def self.connect(binding = "DB")
      Client.new(binding)
    end
  end
end
