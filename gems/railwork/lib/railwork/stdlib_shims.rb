# frozen_string_literal: true

# Pure-Ruby stdlib shims for C extensions omitted from ruby.wasm's
# libruby-static.a (`stringio`, `strscan`, `cgi/escape`, `pathname`, `monitor`,
# `etc`, `fcntl`, `date`, `bigdecimal`, `zlib`, `psych`/`yaml`).
#
# Each shim only defines its constant if not already defined and registers its
# feature in $LOADED_FEATURES so Rails 8 gems and user apps `require` cleanly
# inside the single-threaded wasm32-wasip1 isolate.

module Railwork
  module StdlibShims
    def self.provide!(feature)
      $LOADED_FEATURES << feature unless $LOADED_FEATURES.include?(feature)
      if feature.end_with?(".rb")
        ["/stdlib/3.3.0/#{feature}", "/stdlib/#{feature}"].each do |path|
          $LOADED_FEATURES << path unless $LOADED_FEATURES.include?(path)
        end
      end
    end
  end
end

if defined?(Encoding)
  {
    ASCII_8BIT: "ASCII-8BIT",
    BINARY: "ASCII-8BIT",
    UTF_8: "UTF-8",
    US_ASCII: "US-ASCII",
    ASCII: "US-ASCII",
    UTF_16BE: "UTF-16BE",
    UTF_16LE: "UTF-16LE",
    UTF_32BE: "UTF-32BE",
    UTF_32LE: "UTF-32LE",
    GB18030: "GB18030",
    UCS_2BE: "UCS-2BE",
    UCS_4BE: "UCS-4BE",
  }.each do |const_name, enc_name|
    unless Encoding.const_defined?(const_name, false)
      begin
        Encoding.const_set(const_name, Encoding.find(enc_name))
      rescue ArgumentError
        nil
      end
    end
  end
end

if defined?(Railwork::TCPSocket)
  module Railwork::StdlibShims::SocketClass
    def open_sockets
      @open_sockets ||= []
    end

    def connect(host, port, tls = false)
      super.tap { |socket| open_sockets << socket unless open_sockets.include?(socket) }
    end

    def close_all!
      sockets = open_sockets.dup
      open_sockets.clear
      sockets.each do |socket|
        socket.close unless socket.closed?
      rescue StandardError
        nil
      end
    end
  end

  module Railwork::StdlibShims::SocketInstance
    def initialize(...)
      super
      sockets = self.class.open_sockets
      sockets << self unless sockets.include?(self)
    end
  end

  Railwork::TCPSocket.singleton_class.prepend(Railwork::StdlibShims::SocketClass)
  Railwork::TCPSocket.prepend(Railwork::StdlibShims::SocketInstance)
end
unless defined?(StringIO)
  class StringIO
    attr_reader :string
    attr_accessor :pos

    def initialize(string = +"", _mode = nil)
      @string = string.dup
      @pos = 0
      @closed = false
    end

    def read(length = nil, outbuf = nil)
      raise IOError, "closed stream" if @closed

      if length.nil?
        return nil if @pos >= @string.bytesize && outbuf.nil?

        chunk = @string.byteslice(@pos, @string.bytesize - @pos) || +""
        @pos = @string.bytesize
        if outbuf
          outbuf.replace(chunk)
          return outbuf
        end
        return chunk
      end

      return +"" if length == 0
      return nil if @pos >= @string.bytesize

      chunk = @string.byteslice(@pos, length)
      @pos += chunk.bytesize
      if outbuf
        outbuf.replace(chunk)
        return outbuf
      end
      chunk
    end

    def write(*args)
      raise IOError, "closed stream" if @closed

      total = 0
      args.each do |arg|
        s = arg.to_s
        if @pos >= @string.bytesize
          @string << s
        else
          @string[@pos, s.bytesize] = s
        end
        @pos += s.bytesize
        total += s.bytesize
      end
      total
    end
    alias << write
    alias puts write
    alias print write

    def gets(sep = $/)
      return nil if @pos >= @string.bytesize

      if sep.nil?
        return read
      end

      idx = @string.index(sep, @pos)
      if idx
        end_pos = idx + sep.bytesize
        out = @string.byteslice(@pos, end_pos - @pos)
        @pos = end_pos
        out
      else
        read
      end
    end

    def rewind
      @pos = 0
      0
    end

    def seek(offset, whence = IO::SEEK_SET)
      case whence
      when 0 then @pos = [offset, 0].max
      when 1 then @pos = [@pos + offset, 0].max
      when 2 then @pos = [@string.bytesize + offset, 0].max
      end
      0
    end

    def size
      @string.bytesize
    end
    alias length size

    def eof?
      @pos >= @string.bytesize
    end
    alias eof eof?

    def set_encoding(*_args)
      self
    end

    def binmode
      @string.force_encoding(Encoding::BINARY)
      self
    end

    def external_encoding
      @string.encoding
    end

    def close
      @closed = true
      nil
    end

    def closed?
      @closed
    end

    def flush
      self
    end

    def each(&block)
      return enum_for(:each) unless block

      while (line = gets)
        block.call(line)
      end
      self
    end
  end
end
Railwork::StdlibShims.provide!("stringio")
Railwork::StdlibShims.provide!("stringio.rb")
Railwork::StdlibShims.provide!("stringio.so")

unless defined?(StringScanner)
  class StringScanner
    attr_reader :string
    attr_accessor :pos

    def initialize(string, _dup = false)
      @string = string.to_s
      @pos = 0
      @matched = nil
      @captures = []
    end

    def eos?
      @pos >= @string.bytesize
    end

    def rest
      @string.byteslice(@pos, @string.bytesize - @pos) || +""
    end

    def scan(pattern)
      re = Regexp.new("\\A(?:#{pattern.source})", pattern.options)
      m = re.match(@string.byteslice(@pos, @string.bytesize - @pos) || "")
      return nil unless m

      @matched = m[0]
      @captures = m.captures
      @pos += @matched.bytesize
      @matched
    end

    def check(pattern)
      re = Regexp.new("\\A(?:#{pattern.source})", pattern.options)
      m = re.match(@string.byteslice(@pos, @string.bytesize - @pos) || "")
      return nil unless m

      @matched = m[0]
      @captures = m.captures
      @matched
    end

    def skip(pattern)
      s = scan(pattern)
      s ? s.bytesize : nil
    end

    def [](index)
      index == 0 ? @matched : @captures[index - 1]
    end

    def matched
      @matched
    end

    def reset
      @pos = 0
      @matched = nil
      @captures = []
      self
    end

    def terminate
      @pos = @string.bytesize
      self
    end
  end
end
Railwork::StdlibShims.provide!("strscan")
Railwork::StdlibShims.provide!("strscan.rb")
Railwork::StdlibShims.provide!("strscan.so")

unless defined?(CGI) && CGI.respond_to?(:escape)
  class CGI
    def self.escape(string)
      string.to_s.b.gsub(/[^a-zA-Z0-9_.\-~]/) do |ch|
        ch == " " ? "+" : format("%%%02X", ch.ord)
      end
    end

    def self.unescape(string, encoding = Encoding::UTF_8)
      str = string.to_s.tr("+", " ").gsub(/%([0-9a-fA-F]{2})/) { [Regexp.last_match(1).to_i(16)].pack("C") }
      str.force_encoding(encoding)
    end

    def self.escapeHTML(string)
      string.to_s.gsub(/[&"<>']/, "&" => "&amp;", '"' => "&quot;", "<" => "&lt;", ">" => "&gt;", "'" => "&#39;")
    end
    class << self
      alias escape_html escapeHTML
    end
  end
end
Railwork::StdlibShims.provide!("cgi/escape")
Railwork::StdlibShims.provide!("cgi/escape.rb")
Railwork::StdlibShims.provide!("cgi/escape.so")

unless defined?(Pathname)
  class Pathname
    def initialize(path)
      @path = path.to_s
    end

    def to_s
      @path
    end
    alias to_str to_s

    def join(*parts)
      joined = parts.reduce(@path) do |acc, part|
        p = part.to_s
        p.start_with?("/") ? p : File.join(acc, p)
      end
      Pathname.new(joined)
    end
    alias / join

    def +(other)
      join(other)
    end

    def dirname
      Pathname.new(File.dirname(@path))
    end

    def basename(*args)
      Pathname.new(File.basename(@path, *args))
    end

    def expand_path(*args)
      Pathname.new(File.expand_path(@path, *args))
    end

    def exist?
      File.exist?(@path) || (defined?(Railwork::VFS) && Railwork::VFS.exist?(@path))
    end

    def directory?
      File.directory?(@path) || (defined?(Railwork::VFS) && Railwork::VFS.directory?(@path))
    end

    def read
      if defined?(Railwork::VFS) && (data = Railwork::VFS.read(@path))
        return data
      end
      File.read(@path)
    end

    def ==(other)
      other.is_a?(Pathname) && @path == other.to_s
    end
    alias eql? ==

    def hash
      @path.hash
    end
  end
end
Railwork::StdlibShims.provide!("pathname")
Railwork::StdlibShims.provide!("pathname.rb")

unless defined?(MonitorMixin)
  module MonitorMixin
    def mon_initialize; end
    def mon_enter; end
    def mon_exit; end
    def mon_synchronize
      yield
    end
    alias synchronize mon_synchronize
  end

  class Monitor
    include MonitorMixin
    def enter; end
    def exit; end
  end
end
Railwork::StdlibShims.provide!("monitor")
Railwork::StdlibShims.provide!("monitor.rb")

unless defined?(Etc)
  module Etc
    def self.nprocessors
      1
    end

    def self.uname
      { sysname: "WASI", nodename: "railwork", release: "1.0", version: "wasm32-wasip1", machine: "wasm32" }
    end
  end
end
Railwork::StdlibShims.provide!("etc")
Railwork::StdlibShims.provide!("etc.rb")

unless defined?(Fcntl)
  module Fcntl
    F_GETFL = 3
    F_SETFL = 4
    O_RDONLY = 0
    O_WRONLY = 1
    O_RDWR = 2
    O_NONBLOCK = 4
    FD_CLOEXEC = 1
  end
end
Railwork::StdlibShims.provide!("fcntl")
Railwork::StdlibShims.provide!("fcntl.rb")

unless defined?(Zlib)
  module Zlib
    def self.crc32(data = "", crc = 0)
      crc ^= 0xffffffff
      data.to_s.each_byte do |b|
        crc ^= b
        8.times { crc = (crc & 1) != 0 ? (crc >> 1) ^ 0xedb88320 : (crc >> 1) }
      end
      crc ^ 0xffffffff
    end
  end
end
Railwork::StdlibShims.provide!("zlib")
Railwork::StdlibShims.provide!("zlib.rb")

unless defined?(YAML) && YAML.respond_to?(:safe_load)
  module Railwork
    module SimpleYaml
      module_function

      def parse(text)
        lines = text.to_s.lines.map(&:rstrip).reject { |l| l.strip.empty? || l.strip.start_with?("#") || l.strip == "---" }
        return {} if lines.empty?

        val, = parse_block(lines, 0, indent_of(lines[0]))
        val
      end

      def indent_of(line)
        line.length - line.lstrip.length
      end

      def parse_block(lines, idx, base_indent)
        first = lines[idx].lstrip
        if first.start_with?("- ")
          parse_array(lines, idx, base_indent)
        else
          parse_map(lines, idx, base_indent)
        end
      end

      def parse_array(lines, idx, base_indent)
        arr = []
        while idx < lines.length
          line = lines[idx]
          ind = indent_of(line)
          break if ind < base_indent

          stripped = line.lstrip
          break unless stripped.start_with?("- ") || stripped == "-"

          rest = stripped[2..].to_s.strip
          if rest.empty?
            idx += 1
            if idx < lines.length && indent_of(lines[idx]) > ind
              child, idx = parse_block(lines, idx, indent_of(lines[idx]))
              arr << child
            else
              arr << nil
            end
          else
            arr << scalar(rest)
            idx += 1
          end
        end
        [arr, idx]
      end

      def parse_map(lines, idx, base_indent)
        map = {}
        while idx < lines.length
          line = lines[idx]
          ind = indent_of(line)
          break if ind < base_indent

          stripped = line.lstrip
          break if stripped.start_with?("- ")

          key, sep, rest = stripped.partition(":")
          break if sep.empty?

          k = key.strip.gsub(/\A['"]|['"]\z/, "")
          val_str = rest.strip
          idx += 1
          if val_str.empty?
            if idx < lines.length && indent_of(lines[idx]) > ind
              child, idx = parse_block(lines, idx, indent_of(lines[idx]))
              map[k] = child
            else
              map[k] = nil
            end
          else
            map[k] = scalar(val_str)
          end
        end
        [map, idx]
      end

      def scalar(raw)
        s = raw.strip
        return nil if s == "~" || s == "null"
        return true if s == "true"
        return false if s == "false"
        return s.to_i if s.match?(/\A-?\d+\z/)
        return s.to_f if s.match?(/\A-?\d+\.\d+\z/)
        if (s.start_with?('"') && s.end_with?('"')) || (s.start_with?("'") && s.end_with?("'"))
          return s[1..-2]
        end
        s
      end
    end
  end

  module Psych
    class SyntaxError < StandardError; end

    def self.load_tags
      @load_tags ||= {}
    end

    def self.dump_tags
      @dump_tags ||= {}
    end

    def self.safe_load(yaml, **_opts)
      Railwork::SimpleYaml.parse(yaml)
    end

    def self.load(yaml, **_opts)
      safe_load(yaml)
    end

    def self.dump(obj)
      JSON.generate(obj)
    end
  end
  YAML = Psych unless defined?(YAML)
end
Railwork::StdlibShims.provide!("yaml")
Railwork::StdlibShims.provide!("yaml.rb")
Railwork::StdlibShims.provide!("psych")
Railwork::StdlibShims.provide!("psych.rb")
