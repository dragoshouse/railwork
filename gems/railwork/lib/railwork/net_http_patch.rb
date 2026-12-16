# frozen_string_literal: true

# Railwork Net::HTTP bridge -> Railwork::HTTP.fetch (Binary Frame v2 -> host_http_fetch).
#
# Intercepts standard Net::HTTP calls so gems and application code (including
# Firebase REST clients, Neon/Postgres HTTP proxies, and Mongo Data API) execute
# over V8's JSPI-suspended fetch() without POSIX sockets or OpenSSL BIOs.

module Net
  class HTTPResponse
    attr_reader :code, :message, :body

    def initialize(code, body, headers = [])
      @code = code.to_s
      @message = code.to_s
      @body = body.to_s
      @headers = {}
      headers.each do |k, v|
        key = k.to_s.downcase
        (@headers[key] ||= []) << v.to_s
      end
    end

    def [](key)
      vals = @headers[key.to_s.downcase]
      vals ? vals.join(", ") : nil
    end

    def get_fields(key)
      @headers[key.to_s.downcase]&.dup
    end

    def to_hash
      @headers.transform_values(&:dup)
    end
    alias each_header each_pair if respond_to?(:each_pair)

    def each_header
      return enum_for(:each_header) unless block_given?

      @headers.each { |k, vals| yield k, vals.join(", ") }
    end

    def is_a?(klass)
      return true if klass == Net::HTTPSuccess && code.to_i.between?(200, 299)
      return true if klass == Net::HTTPRedirection && code.to_i.between?(300, 399)
      return true if klass == Net::HTTPClientError && code.to_i.between?(400, 499)
      return true if klass == Net::HTTPServerError && code.to_i.between?(500, 599)

      super
    end
    alias kind_of? is_a?

    def value
      return nil if code.to_i.between?(200, 299)

      raise Net::HTTPFatalError.new("HTTP #{code}", self)
    end
  end

  class HTTPSuccess < HTTPResponse; end
  class HTTPOK < HTTPSuccess; end
  class HTTPCreated < HTTPSuccess; end
  class HTTPNoContent < HTTPSuccess; end
  class HTTPRedirection < HTTPResponse; end
  class HTTPClientError < HTTPResponse; end
  class HTTPBadRequest < HTTPClientError; end
  class HTTPUnauthorized < HTTPClientError; end
  class HTTPForbidden < HTTPClientError; end
  class HTTPNotFound < HTTPClientError; end
  class HTTPServerError < HTTPResponse; end
  class HTTPInternalServerError < HTTPServerError; end

  class HTTPFatalError < StandardError
    attr_reader :response

    def initialize(msg, response = nil)
      @response = response
      super(msg)
    end
  end

  class HTTPGenericRequest
    attr_reader :method, :path
    attr_accessor :body

    def initialize(method, path, initheader = nil)
      @method = method.to_s.upcase
      @path = path.to_s
      @headers = {}
      initheader&.each { |k, v| @headers[k.to_s.downcase] = v.to_s }
      @body = nil
    end

    def []=(key, val)
      @headers[key.to_s.downcase] = val.to_s
    end

    def [](key)
      @headers[key.to_s.downcase]
    end

    def content_type=(val)
      self["content-type"] = val
    end

    def header_pairs
      @headers.map { |k, v| [k, v] }
    end
  end

  class HTTP
    class Get < HTTPGenericRequest
      def initialize(path, initheader = nil) = super("GET", path, initheader)
    end

    class Post < HTTPGenericRequest
      def initialize(path, initheader = nil) = super("POST", path, initheader)
    end

    class Put < HTTPGenericRequest
      def initialize(path, initheader = nil) = super("PUT", path, initheader)
    end

    class Patch < HTTPGenericRequest
      def initialize(path, initheader = nil) = super("PATCH", path, initheader)
    end

    class Delete < HTTPGenericRequest
      def initialize(path, initheader = nil) = super("DELETE", path, initheader)
    end

    class Head < HTTPGenericRequest
      def initialize(path, initheader = nil) = super("HEAD", path, initheader)
    end

    attr_accessor :address, :port, :use_ssl, :verify_mode, :open_timeout, :read_timeout

    def initialize(address, port = nil)
      @address = address.to_s
      @port = (port || 80).to_i
      @use_ssl = (@port == 443)
    end

    def use_ssl?
      !!@use_ssl
    end

    def start
      return yield(self) if block_given?

      self
    end

    def request(req, body = nil)
      scheme = use_ssl? ? "https" : "http"
      default_port = use_ssl? ? 443 : 80
      host_part = (@port == default_port) ? @address : "#{@address}:#{@port}"
      url = req.path.start_with?("http://", "https://") ? req.path : "#{scheme}://#{host_part}#{req.path}"
      payload = body || req.body || ""

      status, resp_headers, resp_body = Railwork::HTTP.fetch(req.method, url, req.header_pairs, payload)
      klass = response_class_for(status)
      klass.new(status, resp_body, resp_headers)
    end

    def get(path, initheader = nil)
      request(Get.new(path, initheader))
    end

    def post(path, data, initheader = nil)
      req = Post.new(path, initheader)
      req.body = data
      request(req)
    end

    def self.start(address, port = nil, use_ssl: nil)
      http = new(address, port || (use_ssl ? 443 : 80))
      http.use_ssl = use_ssl unless use_ssl.nil?
      http.start { |h| yield h }
    end

    def self.get_response(uri_or_host, path = nil, port = nil)
      if path
        http = new(uri_or_host.to_s, port || 80)
        http.get(path)
      else
        url = uri_or_host.to_s
        status, resp_headers, resp_body = Railwork::HTTP.fetch("GET", url, [], "")
        new("localhost", 80).send(:response_class_for, status).new(status, resp_body, resp_headers)
      end
    end

    def self.get(uri_or_host, path = nil, port = nil)
      get_response(uri_or_host, path, port).body
    end

    def self.post(uri, data, headers = {})
      url = uri.to_s
      hdrs = headers.map { |k, v| [k.to_s.downcase, v.to_s] }
      status, resp_headers, resp_body = Railwork::HTTP.fetch("POST", url, hdrs, data.to_s)
      new("localhost", 80).send(:response_class_for, status).new(status, resp_body, resp_headers)
    end

    private

    def response_class_for(status)
      case status.to_i
      when 200 then HTTPOK
      when 201 then HTTPCreated
      when 204 then HTTPNoContent
      when 202..299 then HTTPSuccess
      when 300..399 then HTTPRedirection
      when 400 then HTTPBadRequest
      when 401 then HTTPUnauthorized
      when 403 then HTTPForbidden
      when 404 then HTTPNotFound
      when 402..499 then HTTPClientError
      when 500 then HTTPInternalServerError
      when 501..599 then HTTPServerError
      else HTTPResponse
      end
    end
  end
end

if defined?(Railwork::StdlibShims)
  Railwork::StdlibShims.provide!("net/http")
  Railwork::StdlibShims.provide!("net/http.rb")
end
