# frozen_string_literal: true

require "railwork/abi_generated"
require "json"

module Railwork
  module D1
    class Error < StandardError; end
    class ValidationError < Error; end
    class EncodingError < ValidationError; end
    class PrecisionError < Error; end
    class BindingError < Error; end
    class OutcomeUnknown < Error; end
    class ResultUnavailable < Error; end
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

    Result = Struct.new(:changes, :last_row_id, :columns, :rows, :statements, keyword_init: true)

    module Wire
      private

      def encode_frame(mode, statements)
        binding_name = d1_binding.encode(Encoding::UTF_8).b
        frame = +"".b
        request = Railwork::ABI::D1_EXEC_REQUEST_FRAME
        statement = Railwork::ABI::D1_STATEMENT
        cell = Railwork::ABI::D1_CELL
        raise ArgumentError, "D1 binding or statement count exceeds frame limits" if binding_name.empty? || binding_name.bytesize > 255 || statements.length > 65_535
        frame << [binding_name.bytesize].pack(request[:binding][1]) << binding_name
        frame << [mode, statements.length].pack(request[:mode][1] + request[:statements][1])
        statements.each do |sql, params|
          sql_bytes = sql.to_s.encode(Encoding::UTF_8).b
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

      def validate_d1_integer(value)
        unless (-Railwork::D1::MAX_SAFE_INTEGER..Railwork::D1::MAX_SAFE_INTEGER).cover?(value)
          raise Railwork::D1::PrecisionError, "D1 integer exceeds safe JavaScript precision; use TEXT"
        end
        value
      end

      def validate_d1_float(value)
        if !value.finite? || (value.abs > Railwork::D1::MAX_SAFE_INTEGER && value == value.truncate)
          raise Railwork::D1::PrecisionError, "D1 float is non-finite or exceeds safe integral precision"
        end
        value
      end

      def decode_frame(frame, expected_metadata: nil)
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
          {
          "RW_D1_BINDING: " => BindingError, "RW_D1_OUTCOME_UNKNOWN: " => OutcomeUnknown,
          "RW_D1_RESULT_UNAVAILABLE: RW_D1_PRECISION: " => PrecisionError,
          "RW_D1_RESULT_UNAVAILABLE: " => ResultUnavailable, "RW_D1_PRECISION: " => PrecisionError
        }.each do |prefix, error_class|
          raise error_class, message.delete_prefix(prefix) if message.start_with?(prefix)
        end
          raise Railwork::D1::Error, message
        end

        changes = read.call(response[:changes])
        last_row_id = validate_d1_integer(read.call(response[:last_row_id]))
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
            when 0
              raise Railwork::D1::Error, "invalid D1 null payload" unless bytes.empty?
              nil
            when 1
              raise Railwork::D1::Error, "invalid D1 integer payload" unless bytes.bytesize == cell[:integer_value][0]
              validate_d1_integer(bytes.unpack1(cell[:integer_value][1]))
            when 2
              raise Railwork::D1::Error, "invalid D1 float payload" unless bytes.bytesize == cell[:float_value][0]
              validate_d1_float(bytes.unpack1(cell[:float_value][1]))
            when 3
              value = bytes.force_encoding(Encoding::UTF_8)
              raise Railwork::D1::Error, "invalid D1 UTF-8 payload" unless value.valid_encoding?
              value
            when 4 then bytes.b
            else
              raise Railwork::D1::Error, "unknown D1 value type tag #{tag}"
            end
          end
        end
        if expected_metadata
          size = read.call(Railwork::ABI::D1_RESULT_METADATA[:statements])
          statements = JSON.parse(take.call(size))
          unless statements.is_a?(Array) && statements.length == expected_metadata && statements.all? { |entry| entry.is_a?(Hash) }
            raise Railwork::D1::Error, "invalid D1 metadata"
          end
        end
        raise Railwork::D1::Error, "trailing D1 response frame" unless pos == frame.bytesize
        Railwork::D1::Result.new(changes: changes, last_row_id: last_row_id, columns: columns, rows: rows, statements: statements)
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
        execute_statements(1, [prepare(sql).bind(*params)])
      end

      def execute(sql, *params)
        execute_statements(2, [prepare(sql).bind(*params)])
      end

      def batch(*statements)
        execute_statements(3, statements)
      end

      private

      def d1_binding = binding

      def execute_statements(mode, statements)
        if statements.empty? || !statements.all? { |s| s.is_a?(Statement) && s.binding == binding }
          raise ArgumentError, "D1 batch requires statements from one binding"
        end
        frame = encode_frame(mode + 3, statements.map { |s| [s.sql, s.params] })
        response = Railwork::D1.exec_frame(frame)
        raise OutcomeUnknown, "missing D1 host response; check write state before retrying" if response.nil?
        decode_frame(response, expected_metadata: statements.length)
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
