# frozen_string_literal: true

require "minitest/autorun"
require "json"
$LOAD_PATH.unshift(File.expand_path("../lib", __dir__), File.expand_path("../../railwork/lib", __dir__))
require "railwork/d1"

class TextBinaryTest < Minitest::Test
  def setup
    @calls = 0
    @last_frame = nil
    @client = Railwork::D1.connect("DB")
    test_obj = self
    @original_exec = Railwork::D1.method(:exec_frame) if Railwork::D1.respond_to?(:exec_frame)
    Railwork::D1.define_singleton_method(:exec_frame) do |frame|
      test_obj.record_frame(frame)
      [1, 0, 0, 0, 0, 4].pack("CVq<vVV") + "[]"
    end
  end

  def teardown
    if @original_exec
      Railwork::D1.define_singleton_method(:exec_frame, @original_exec)
    else
      Railwork::D1.singleton_class.remove_method(:exec_frame) if Railwork::D1.respond_to?(:exec_frame)
    end
  end

  def record_frame(frame)
    @calls += 1
    @last_frame = frame
  end

  def encode(value)
    @client.send(:encode_param, value)
  end

  def test_text_boundary_validates_and_preserves_utf8
    assert_equal [3, "A".b], encode("A")
    assert_equal [3, "José".b], encode("José")
    assert_equal [3, "".b], encode("")
    assert_equal [3, "a\0b".b], encode("a\0b")

    from_json = JSON.parse('{"code":"José"}').fetch("code")
    assert_equal Encoding::UTF_8, from_json.encoding
    assert_equal [3, "José".b], encode(from_json)

    header_bytes = "José".b
    assert_equal Encoding::ASCII_8BIT, header_bytes.encoding
    validated = Railwork::D1.text(header_bytes)
    assert_equal Encoding::UTF_8, validated.encoding
    assert validated.frozen?
    assert_equal [3, "José".b], encode(validated)

    iso = "Jos\xE9".dup.force_encoding(Encoding::ISO_8859_1)
    assert_equal [3, "José".b], encode(Railwork::D1.text(iso))
  end

  def test_binary_boundary_stays_blob_even_for_printable_bytes
    assert_equal [4, "A".b], encode("A".b)
    assert_equal [4, "A".b], encode(Railwork::D1.blob("A"))
    assert_equal [4, "".b], encode("".b)
    assert_equal [4, "".b], encode(Railwork::D1.blob(""))
    assert_equal [4, "\x00\xFF\x80".b], encode(Railwork::D1.blob("\x00\xFF\x80"))
    assert_equal Encoding::ASCII_8BIT, Railwork::D1.blob("A").encoding
    assert Railwork::D1.blob("A").frozen?
  end

  def test_invalid_utf8_rejected_before_dispatch
    assert_raises(Railwork::D1::EncodingError) { Railwork::D1.text("\xFF\xFE".b) }
    invalid_utf8 = "\xC3\x28".dup.force_encoding(Encoding::UTF_8)
    assert_raises(Railwork::D1::EncodingError) { Railwork::D1.text(invalid_utf8) }
    assert_raises(Railwork::D1::EncodingError) { @client.query("SELECT ?", invalid_utf8) }
    assert_equal 0, @calls
  end

  def test_non_string_rejected_for_text_and_blob
    assert_raises(TypeError) { Railwork::D1.text(123) }
    assert_raises(TypeError) { Railwork::D1.blob(123) }
  end
end
