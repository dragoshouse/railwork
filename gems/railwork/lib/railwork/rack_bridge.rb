# frozen_string_literal: true

# Railwork::RackBridge — Rack 3 adapter invoked directly from the Rust core
# via rb_funcallv (Railwork::RackBridge.dispatch).

begin
  require "stringio"
rescue LoadError
  StringIO = nil unless defined?(StringIO)
end

module Railwork
  module RackBridge
    class ResponseTooLarge < StandardError; end
    private_constant :ResponseTooLarge

    @app = nil
    @boot_error = nil

    class << self
      attr_accessor :app, :boot_error

      # Entry point called from Rust on every request.
      def dispatch(method, path, query, headers, body)
        if normalize_path(path) == "/_railwork/queue"
          return [404, [["content-type", "text/plain; charset=utf-8"]], "Not found"]
        end
        if @app.nil?
          msg = @boot_error ? "Railwork: boot error: #{@boot_error}" : "Railwork: no Rack app loaded"
          return [404, [["content-type", "text/plain; charset=utf-8"]], msg]
        end

        env = build_env(method, path, query, headers, body)
        status, resp_headers, resp_body = @app.call(env)

        status = status.to_i
        flat_headers = flatten_headers(resp_headers)
        if status == 204
          flat_headers.reject! { |key, _| key == "content-length" || key == "transfer-encoding" }
        end
        skip_body = env["REQUEST_METHOD"] == "HEAD" || (100..199).cover?(status) || [204, 205, 304].include?(status)
        output = skip_body ? +"".b : collect_body(resp_body)
        [status, flat_headers, output]
      rescue ResponseTooLarge
        [502, [["content-type", "text/plain; charset=utf-8"]], "Railwork response exceeds configured body limit"]
      ensure
        begin
          resp_body.close if resp_body.respond_to?(:close)
        ensure
          if defined?(Railwork::TCPSocket) && Railwork::TCPSocket.respond_to?(:close_all!)
            Railwork::TCPSocket.close_all!
          end
        end
      end

      def dispatch_job(payload)
        return [500, "Railwork: application unavailable"] unless @app
        return [500, "Railwork: no job runner loaded"] unless defined?(Railwork::QueueRunner)

        Railwork::QueueRunner.run(payload)
      ensure
        if defined?(Railwork::TCPSocket) && Railwork::TCPSocket.respond_to?(:close_all!)
          Railwork::TCPSocket.close_all!
        end
      end

      def load_config_ru(path = "/app/config.ru")
        source = read_ruby_source(path)
        raise "Railwork: config.ru not found at #{path}" if source.nil?

        @app = evaluate_config_ru(source, path)
      end

      def read_app_file(path)
        path_s = path.to_s
        return read_ruby_source(path_s) if path_s.end_with?(".rb", ".ru")

        read_raw_app_file(path_s)
      end

      def read_ruby_source(path)
        raw = read_raw_app_file(path)
        return nil if raw.nil?

        decode_ruby_source(raw)
      end

      def decode_ruby_source(raw)
        return nil if raw.nil?

        source = raw.dup.force_encoding(Encoding::BINARY)
        bom = source.start_with?("\xEF\xBB\xBF".b)
        body = bom ? source.byteslice(3, source.bytesize - 3) : source
        magic = extract_magic_encoding(body)
        if magic
          encoding = Encoding.find(magic)
          if bom && encoding != Encoding::UTF_8
            raise ArgumentError, "UTF-8 BOM conflicts with magic encoding #{encoding.name}"
          end

          return body.dup.force_encoding(encoding)
        end

        body.dup.force_encoding(Encoding::UTF_8)
      end

      private

      def read_raw_app_file(path)
        if defined?(Railwork::VFS) && Railwork::VFS.respond_to?(:read)
          contents = Railwork::VFS.read(path)
          return contents unless contents.nil?
        end
        File.binread(path) if File.exist?(path.to_s)
      end

      def extract_magic_encoding(bytes)
        lines = bytes.split("\n".b, 3)
        line = lines[0].to_s
        line = lines[1].to_s if line.start_with?("#!".b)
        line = line.chomp("\r".b)
        return nil unless line.start_with?("#".b)

        if (match = /\A#.*-\*-.*\bcoding\s*[:=]\s*([A-Za-z0-9_-]+).*-\*-/i.match(line))
          return match[1]
        end
        if (match = /\A#[^\r\n]*\b(?:en)?coding\s*[:=]\s*([A-Za-z0-9_-]+)/i.match(line))
          return match[1]
        end

        nil
      end

      def build_env(method, path, query, headers, body)
        env = {
          "REQUEST_METHOD" => method.to_s.upcase,
          "PATH_INFO" => normalize_path(path),
          "QUERY_STRING" => query.to_s,
          "SERVER_NAME" => "railwork",
          "SERVER_PORT" => "443",
          "SCRIPT_NAME" => "",
          "rack.version" => [3, 0],
          "rack.url_scheme" => "https",
          "rack.input" => build_input(body),
          "rack.errors" => $stderr,
          "rack.multithread" => false,
          "rack.multiprocess" => false,
          "rack.run_once" => true,
        }

        headers.each do |key, value|
          name = key.to_s.downcase
          case name
          when "host"
            env["HTTP_HOST"] = value.to_s
            host, port = value.to_s.split(":", 2)
            env["SERVER_NAME"] = host unless host.nil? || host.empty?
            env["SERVER_PORT"] = port if port && !port.empty?
          when "x-forwarded-proto"
            env["HTTP_X_FORWARDED_PROTO"] = value.to_s
            env["rack.url_scheme"] = value.to_s if value.to_s == "http" || value.to_s == "https"
          when "content-type"
            env["CONTENT_TYPE"] = value.to_s
          when "content-length"
            env["CONTENT_LENGTH"] = value.to_s
          else
            env["HTTP_#{name.upcase.tr('-', '_')}"] = value.to_s
          end
        end

        env["CONTENT_LENGTH"] ||= body ? body.bytesize.to_s : "0"
        env
      end

      def build_input(body)
        data = body ? body.to_s.dup : +""
        data.force_encoding(Encoding::BINARY)
        if defined?(StringIO) && StringIO
          StringIO.new(data)
        else
          data
        end
      end

      def normalize_path(path)
        p = path.to_s
        p = "/#{p}" unless p.start_with?("/")
        p.empty? ? "/" : p
      end

      def flatten_headers(resp_headers)
        flat = []
        resp_headers.each do |key, value|
          k = key.to_s.downcase
          values = value.is_a?(Array) ? value : value.to_s.split("\n")
          values.each { |one| flat << [k, one.to_s] }
        end
        flat
      end

      def collect_body(resp_body)
        output = +"".b
        limit = Integer(ENV["RAILWORK_MAX_RESPONSE_BODY_BYTES"] || "8388608", 10)
        raise ArgumentError, "invalid Railwork response body limit" unless (1..33_554_432).cover?(limit)

        resp_body.each do |chunk|
          raise TypeError, "Rack response chunks must be Strings" unless chunk.is_a?(String)
          raise ResponseTooLarge if chunk.bytesize > limit - output.bytesize

          output << chunk.b
        end
        output
      end

      def evaluate_config_ru(source, path)
        if defined?(Rack) && defined?(Rack::Builder)
          builder = Rack::Builder.new
          builder.instance_eval(source, path.to_s, 1)
          builder.to_app
        else
          dsl = ConfigRuDsl.new
          dsl.instance_eval(source, path.to_s, 1)
          app = dsl.app
          raise "Railwork: #{path} did not call `run app`" if app.nil?

          app
        end
      end
    end

    class ConfigRuDsl
      attr_reader :app

      def initialize
        @middlewares = []
      end

      def use(middleware, *args, &block)
        @middlewares << [middleware, args, block]
      end

      def run(app)
        @app = @middlewares.reverse.reduce(app) do |inner, (mw, args, blk)|
          blk ? mw.new(inner, *args, &blk) : mw.new(inner, *args)
        end
      end

      def map(*_args)
        nil
      end
    end
  end
end
