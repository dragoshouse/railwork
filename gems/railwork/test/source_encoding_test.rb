# frozen_string_literal: true

require "minitest/autorun"
require "tmpdir"
require_relative "../lib/railwork/rack_bridge"

class SourceEncodingTest < Minitest::Test
  def test_default_source_encoding_is_utf8
    raw = "VALUE = \"Jos\xC3\xA9\"".b
    decoded = Railwork::RackBridge.decode_ruby_source(raw)
    assert_equal Encoding::UTF_8, decoded.encoding
    assert_equal "José", eval(decoded, binding, "default.ru", 1)
  end

  def test_magic_comment_binary_is_respected
    raw = "# encoding: binary\n\"A\"".b
    decoded = Railwork::RackBridge.decode_ruby_source(raw)
    assert_equal Encoding::ASCII_8BIT, decoded.encoding
    lit = eval(decoded, binding, "binary.ru", 1)
    assert_equal Encoding::ASCII_8BIT, lit.encoding
    assert_equal "A".b, lit
  end

  def test_magic_comment_us_ascii_and_emacs_style
    us_ascii = "# coding=us-ascii\n\"ok\"".b
    assert_equal Encoding::US_ASCII, Railwork::RackBridge.decode_ruby_source(us_ascii).encoding

    emacs = "# -*- mode: ruby; coding: utf-8 -*-\n\"ok\"".b
    assert_equal Encoding::UTF_8, Railwork::RackBridge.decode_ruby_source(emacs).encoding
  end

  def test_shebang_checks_second_line_magic_comment
    raw = "#!/usr/bin/env ruby\n# encoding: ascii-8bit\n\"A\"".b
    decoded = Railwork::RackBridge.decode_ruby_source(raw)
    assert_equal Encoding::ASCII_8BIT, decoded.encoding
    lit = eval(decoded, binding, "shebang.rb", 1)
    assert_equal Encoding::ASCII_8BIT, lit.encoding
  end

  def test_utf8_bom_stripped_and_conflicting_magic_rejected
    bom_utf8 = "\xEF\xBB\xBF\"Jos\xC3\xA9\"".b
    decoded = Railwork::RackBridge.decode_ruby_source(bom_utf8)
    assert_equal Encoding::UTF_8, decoded.encoding
    assert_equal "José", eval(decoded, binding, "bom.rb", 1)

    conflict = "\xEF\xBB\xBF# encoding: ascii-8bit\n\"A\"".b
    assert_raises(ArgumentError) { Railwork::RackBridge.decode_ruby_source(conflict) }
  end

  def test_unknown_magic_encoding_raises
    assert_raises(ArgumentError) { Railwork::RackBridge.decode_ruby_source("# encoding: nonexistent-99\n".b) }
  end

  def test_load_config_ru_preserves_utf8_and_leaves_non_ruby_raw
    Dir.mktmpdir do |dir|
      ru = File.join(dir, "config.ru")
      File.binwrite(ru, "run ->(_env) { [200, {}, [\"Jos\xC3\xA9\"]] }".b)
      bin = File.join(dir, "data.bin")
      File.binwrite(bin, "\x00\xFF".b)

      app = Railwork::RackBridge.load_config_ru(ru)
      literal = app.call({}).fetch(2).fetch(0)
      assert_equal Encoding::UTF_8, literal.encoding
      assert_equal "José", literal

      raw_bytes = Railwork::RackBridge.read_app_file(bin)
      assert_equal Encoding::ASCII_8BIT, raw_bytes.encoding
      assert_equal "\x00\xFF".b, raw_bytes
    end
  end

  def test_vfs_raw_bytes_remain_binary
    raw = "\xC3\xA9".b
    stub_vfs = Module.new do
      define_singleton_method(:read) { |_path| raw }
    end
    had_vfs = Railwork.const_defined?(:VFS, false)
    old_vfs = Railwork.const_get(:VFS, false) if had_vfs
    Railwork.send(:remove_const, :VFS) if had_vfs
    Railwork.const_set(:VFS, stub_vfs)
    begin
      assert_equal Encoding::ASCII_8BIT, Railwork::VFS.read("/app/config.ru").encoding
      assert_equal Encoding::UTF_8, Railwork::RackBridge.read_app_file("/app/config.ru").encoding
      assert_equal Encoding::ASCII_8BIT, Railwork::RackBridge.read_app_file("/app/asset.bin").encoding
    ensure
      Railwork.send(:remove_const, :VFS)
      Railwork.const_set(:VFS, old_vfs) if had_vfs
    end
  end
end
