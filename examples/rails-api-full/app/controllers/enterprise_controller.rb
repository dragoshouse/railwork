# frozen_string_literal: true

require "digest"
require "json"

module RailsApiFull
  class EnterpriseController
    def self.json_body(env)
      raw = RailsApiFull.read_body(env)
      raw.empty? ? {} : JSON.parse(raw)
    end

    def self.respond(status, payload)
      [status, { "content-type" => "application/json" }, [JSON.generate(payload)]]
    end

    def self.text_binary(env)
      db = Railwork::D1.connect
      payload = json_body(env)
      header_val = env["HTTP_X_RW_TEXT"]

      seeded_a = db.query("SELECT id, label FROM catalog WHERE id = ?", "A").rows
      seeded_jose = db.query("SELECT id, label FROM catalog WHERE id = ?", "José").rows
      json_hits = db.query("SELECT id, label FROM catalog WHERE id = ?", payload["label"].to_s).rows
      header_hits = header_val ? db.query("SELECT id, label FROM catalog WHERE id = ?", Railwork::D1.text(header_val)).rows : []

      db.execute("CREATE TABLE IF NOT EXISTS rw_tb_test (id TEXT PRIMARY KEY, val_text TEXT, val_blob BLOB)")
      db.execute("DELETE FROM rw_tb_test")

      raw_blob = "A".b
      nul_text = "a\x00b"
      nul_blob = "a\x00b".b
      db.execute(
        "INSERT INTO rw_tb_test (id, val_text, val_blob) VALUES (?, ?, ?)",
        "row1", nul_text, nul_blob
      )
      db.execute(
        "INSERT INTO rw_tb_test (id, val_text, val_blob) VALUES (?, ?, ?)",
        "row2", "", Railwork::D1.blob("")
      )
      db.execute(
        "INSERT INTO rw_tb_test (id, val_text, val_blob) VALUES (?, ?, ?)",
        "row3", "A", raw_blob
      )
      db.execute(
        "INSERT INTO rw_tb_test (id, val_text, val_blob) VALUES (?, ?, ?)",
        "row4", "A", Railwork::D1.blob("A")
      )

      types = db.query("SELECT id, typeof(val_text), typeof(val_blob), length(val_blob) FROM rw_tb_test ORDER BY id").rows
      row1 = db.query("SELECT val_text, val_blob FROM rw_tb_test WHERE id = ?", "row1").rows.first
      row2 = db.query("SELECT val_text, val_blob FROM rw_tb_test WHERE id = ?", "row2").rows.first
      row3 = db.query("SELECT val_text, val_blob FROM rw_tb_test WHERE id = ?", "row3").rows.first
      row4 = db.query("SELECT val_text, val_blob FROM rw_tb_test WHERE id = ?", "row4").rows.first

      invalid_rejected = begin
        bad = "\xFF".dup.force_encoding(Encoding::UTF_8)
        db.execute("INSERT INTO rw_tb_test (id, val_text, val_blob) VALUES (?, ?, ?)", "bad", bad, raw_blob)
        false
      rescue Railwork::D1::ValidationError, Railwork::D1::EncodingError
        db.query("SELECT COUNT(*) FROM rw_tb_test WHERE id = ?", "bad").rows == [[0]]
      end

      unique_ok = begin
        db.execute("INSERT INTO rw_tb_test (id, val_text, val_blob) VALUES (?, ?, ?)", "row3", "dup", raw_blob)
        false
      rescue Railwork::D1::Error
        true
      end

      respond(200, {
        "seeded_a" => seeded_a,
        "seeded_jose" => seeded_jose,
        "json_hits" => json_hits,
        "header_hits" => header_hits,
        "types" => types,
        "nul_text_encoding" => row1[0].encoding.name,
        "nul_text_len" => row1[0].length,
        "nul_text_exact" => row1[0] == nul_text,
        "nul_blob_encoding" => row1[1].encoding.name,
        "nul_blob_bytes" => row1[1].bytes,
        "empty_text" => row2[0],
        "empty_blob_bytes" => row2[1].bytes,
        "row3_blob_bytes" => row3[1].bytes,
        "row4_blob_bytes" => row4[1].bytes,
        "invalid_rejected" => invalid_rejected,
        "unique_ok" => unique_ok,
        "literal_encoding" => "José".encoding.name,
      })
    end

    def self.outcomes(_env)
      db = Railwork::D1.connect
      db.execute("CREATE TABLE IF NOT EXISTS rw_outcomes (id INTEGER PRIMARY KEY AUTOINCREMENT, label TEXT NOT NULL)")
      db.execute("DELETE FROM rw_outcomes")

      pre_err = begin
        db.execute("INSERT INTO rw_outcomes (label) VALUES (?)", 9_007_199_254_740_993)
        nil
      rescue Railwork::D1::PrecisionError => e
        { "class" => e.class.name, "phase" => e.phase.to_s, "cause" => e.cause_category.to_s, "before_dispatch" => e.before_dispatch? }
      end
      after_pre_count = db.query("SELECT COUNT(*) FROM rw_outcomes").rows[0][0]

      post_err = begin
        db.query("INSERT INTO rw_outcomes (label) VALUES ('committed') RETURNING 9007199254740993")
        nil
      rescue Railwork::D1::ResultUnavailable => e
        {
          "class" => e.class.name,
          "phase" => e.phase.to_s,
          "cause" => e.cause_category.to_s,
          "execution_confirmed" => e.execution_confirmed?,
          "result_unavailable" => e.result_unavailable?,
        }
      end
      after_post_count = db.query("SELECT COUNT(*) FROM rw_outcomes").rows[0][0]

      safe_pos = 9_007_199_254_740_991
      safe_neg = -9_007_199_254_740_991
      boundaries = {
        "safe_pos" => db.query("SELECT ?", safe_pos).rows[0][0],
        "safe_neg" => db.query("SELECT ?", safe_neg).rows[0][0],
        "pos_2p53_rejected" => begin; db.query("SELECT ?", 2**53); false; rescue Railwork::D1::PrecisionError; true; end,
        "neg_2p53_rejected" => begin; db.query("SELECT ?", -(2**53)); false; rescue Railwork::D1::PrecisionError; true; end,
        "pos_i64_max_rejected" => begin; db.query("SELECT ?", (2**63) - 1); false; rescue Railwork::D1::PrecisionError; true; end,
        "neg_i64_min_rejected" => begin; db.query("SELECT ?", -(2**63)); false; rescue Railwork::D1::PrecisionError; true; end,
        "nan_rejected" => begin; db.query("SELECT ?", Float::NAN); false; rescue Railwork::D1::PrecisionError; true; end,
        "inf_rejected" => begin; db.query("SELECT ?", Float::INFINITY); false; rescue Railwork::D1::PrecisionError; true; end,
        "exact_neg" => db.query("SELECT ?", Railwork::D1.exact_text("-17.00100")).rows[0][0],
        "exact_zero" => db.query("SELECT ?", Railwork::D1.exact_text("+0.00000000")).rows[0][0],
      }

      respond(200, {
        "pre_err" => pre_err,
        "after_pre_count" => after_pre_count,
        "post_err" => post_err,
        "after_post_count" => after_post_count,
        "boundaries" => boundaries,
      })
    end

    def self.batch(env)
      db = Railwork::D1.connect
      payload = json_body(env)
      if payload["mode"] == "oversized"
        db.execute("CREATE TABLE IF NOT EXISTS rw_big (id INTEGER PRIMARY KEY AUTOINCREMENT, body TEXT)")
        db.execute("DELETE FROM rw_big")
        big_text = "x" * 2048
        err = begin
          db.query("INSERT INTO rw_big (body) VALUES (?) RETURNING body", big_text)
          nil
        rescue Railwork::D1::ResultUnavailable => e
          { "class" => e.class.name, "phase" => e.phase.to_s, "cause" => e.cause_category.to_s, "execution_confirmed" => e.execution_confirmed? }
        end
        count = db.query("SELECT COUNT(*) FROM rw_big").rows[0][0]
        return respond(200, { "err" => err, "count" => count })
      end

      db.execute("CREATE TABLE IF NOT EXISTS rw_batch (id INTEGER PRIMARY KEY, name TEXT NOT NULL, qty INTEGER NOT NULL CHECK (qty >= 0))")
      db.execute("CREATE TABLE IF NOT EXISTS _rw_guard (ok INTEGER NOT NULL CHECK (ok = 1))")
      db.execute("DELETE FROM rw_batch")
      db.execute("DELETE FROM _rw_guard")
      db.execute("INSERT INTO rw_batch (id, name, qty) VALUES (1, 'alpha', 5)")

      mixed = db.batch_results(
        db.prepare("SELECT id, name, qty FROM rw_batch WHERE id = ?").bind(1),
        db.prepare("INSERT INTO rw_batch (id, name, qty) VALUES (?, ?, ?) RETURNING id, name").bind(2, "José", 3),
        db.prepare("UPDATE rw_batch SET qty = qty + 1 WHERE id = ? RETURNING qty").bind(1),
        db.prepare("SELECT id, name FROM rw_batch WHERE id = ?").bind(999)
      )

      guard_err = begin
        db.batch_results(
          db.prepare("INSERT INTO rw_batch (id, name, qty) VALUES (?, ?, ?)").bind(3, "should-abort", 1),
          db.prepare("UPDATE rw_batch SET qty = 10 WHERE id = ?").bind(888),
          db.prepare("INSERT INTO _rw_guard (ok) SELECT CASE WHEN changes() = 1 THEN 1 ELSE 0 END")
        )
        nil
      rescue Railwork::D1::Error => e
        { "class" => e.class.name, "phase" => e.phase.to_s, "cause" => e.cause_category.to_s }
      end
      row3_after_guard = db.query("SELECT COUNT(*) FROM rw_batch WHERE id = ?", 3).rows[0][0]

      late_err = begin
        db.batch_results(
          db.prepare("INSERT INTO rw_batch (id, name, qty) VALUES (?, ?, ?)").bind(4, "late-abort", 1),
          db.prepare("UPDATE rw_batch SET qty = -5 WHERE id = ?").bind(1)
        )
        nil
      rescue Railwork::D1::Error => e
        { "class" => e.class.name, "phase" => e.phase.to_s, "cause" => e.cause_category.to_s }
      end
      row4_after_late = db.query("SELECT COUNT(*) FROM rw_batch WHERE id = ?", 4).rows[0][0]

      respond(200, {
        "mixed_count" => mixed.results.length,
        "mixed_r0_cols" => mixed.results[0].columns,
        "mixed_r0_rows" => mixed.results[0].rows,
        "mixed_r1_rows" => mixed.results[1].rows,
        "mixed_r2_rows" => mixed.results[2].rows,
        "mixed_r3_cols" => mixed.results[3].columns,
        "mixed_r3_rows" => mixed.results[3].rows,
        "guard_err" => guard_err,
        "row3_after_guard" => row3_after_guard,
        "late_err" => late_err,
        "row4_after_late" => row4_after_late,
      })
    end

    def self.kv(env)
      payload = json_body(env)
      case payload["op"]
      when "get"
        val = Railwork::KV.get(payload["key"].to_s)
        respond(200, { "found" => !val.nil?, "value" => val })
      when "put"
        ok = Railwork::KV.put(payload["key"].to_s, payload["value"].to_s, payload["ttl"].to_i)
        respond(200, { "ok" => ok })
      when "delete"
        ok = Railwork::KV.delete(payload["key"].to_s)
        respond(200, { "ok" => ok })
      else
        respond(400, { "error" => "unknown_op" })
      end
    rescue Railwork::KV::Error => e
      respond(503, { "error_class" => e.class.name, "message" => e.message })
    end

    def self.idempotency(env)
      db = Railwork::D1.connect
      payload = json_body(env)
      key = payload["key"].to_s
      body_str = payload["payload"].to_s
      return respond(400, { "error" => "missing_key" }) if key.empty?

      if payload["init"]
        db.execute("CREATE TABLE IF NOT EXISTS idem_effects (id INTEGER PRIMARY KEY AUTOINCREMENT, idem_key TEXT NOT NULL UNIQUE, payload TEXT NOT NULL)")
        db.execute("CREATE TABLE IF NOT EXISTS idem_outbox (id INTEGER PRIMARY KEY AUTOINCREMENT, idem_key TEXT NOT NULL UNIQUE, payload TEXT NOT NULL)")
        db.execute("CREATE TABLE IF NOT EXISTS idem_receipts (idem_key TEXT PRIMARY KEY, payload_hash TEXT NOT NULL, effect_id INTEGER NOT NULL, response_json TEXT NOT NULL)")
        db.execute("DELETE FROM idem_receipts")
        db.execute("DELETE FROM idem_outbox")
        db.execute("DELETE FROM idem_effects")
        return respond(200, { "initialized" => true })
      end

      hash = Digest::SHA256.hexdigest(body_str)
      existing = db.query("SELECT payload_hash, response_json FROM idem_receipts WHERE idem_key = ?", key).rows.first
      if existing
        return existing[0] == hash ? respond(200, JSON.parse(existing[1]).merge("replayed" => true)) : respond(409, { "error" => "idempotency_conflict" })
      end

      response_obj = { "idem_key" => key, "payload_hash" => hash, "status" => "applied" }
      response_json = JSON.generate(response_obj)
      begin
        db.batch_results(
          db.prepare("INSERT INTO idem_effects (idem_key, payload) VALUES (?, ?)").bind(key, body_str),
          db.prepare("INSERT INTO idem_outbox (idem_key, payload) VALUES (?, ?)").bind(key, body_str),
          db.prepare("INSERT INTO idem_receipts (idem_key, payload_hash, effect_id, response_json) SELECT ?, ?, id, ? FROM idem_effects WHERE idem_key = ?").bind(key, hash, response_json, key)
        )
        respond(200, response_obj.merge("replayed" => false))
      rescue Railwork::D1::Error => error
        # Reconcile without blindly retrying the write.
        winner = db.query("SELECT payload_hash, response_json FROM idem_receipts WHERE idem_key = ?", key).rows.first
        if winner
          winner[0] == hash ? respond(200, JSON.parse(winner[1]).merge("replayed" => true)) : respond(409, { "error" => "idempotency_conflict" })
        else
          respond(500, { "error" => "write_not_confirmed", "phase" => error.phase.to_s, "code" => error.code })
        end
      end
    end

    def self.uncaught(_env)
      raise RuntimeError, ENV["RAILWORK_VERIFY_CANARY"] || "SECRET_CANARY_UNCAUGHT"
    end

    def self.runtime_checks(_env)
      nfc = "cafe\u0301".unicode_normalize(:nfc)
      nfd = "caf\u00e9".unicode_normalize(:nfd)
      nfkc = "\uFB01".unicode_normalize(:nfkc)
      date_error = begin
        require "date"
        nil
      rescue LoadError => e
        e.message
      end
      respond(200, {
        "unicode_nfc" => nfc,
        "unicode_nfd_match" => (nfd == "cafe\u0301"),
        "unicode_normalized" => "caf\u00e9".unicode_normalized?(:nfc),
        "unicode_nfkc" => nfkc,
        "utf16be_dummy" => Encoding::UTF_16BE.dummy?,
        "ucs2be_alias" => (Encoding::UCS_2BE == Encoding::UTF_16BE),
        "date_load_error" => date_error,
        "time_utc_iso" => Time.utc(2026, 12, 23, 12, 0, 0).strftime("%Y-%m-%dT%H:%M:%SZ"),
      })
    end
  end
end
