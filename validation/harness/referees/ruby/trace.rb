# Which method each call in a project really runs, seen while its tests run. Loaded into ruby by RUBYOPT; writes one
# file a process into $CALLS_OUT.
if (root = ENV["CALLS_ROOT"]) && !defined?(CALLS_SEEN)
  CALLS_SEEN = {}
  CALLS_ROOT = root.end_with?("/") ? root : root + "/"
  CALLS_PID = Process.pid
  tp = TracePoint.new(:call, :c_call) do |t|
    if t.event == :call
      path = t.path.start_with?("/") ? t.path : CALLS_ROOT + t.path.delete_prefix("./")
      at = caller_locations(2, 1)&.first or next
      from = at.absolute_path or next
      next unless from.start_with?(CALLS_ROOT)
      own = path.start_with?(CALLS_ROOT) ? "#{path}:#{t.lineno}" : "library"
      CALLS_SEEN["#{from}\t#{at.lineno}\t#{t.method_id}\t#{own}\t#{t.callee_id}"] ||= 1
    elsif (path = t.path.start_with?("/") || t.path.start_with?("<") ? t.path : CALLS_ROOT + t.path.delete_prefix("./")).start_with?(CALLS_ROOT)
      CALLS_SEEN["#{path}\t#{t.lineno}\t#{t.method_id}\tlibrary\t#{t.callee_id}"] ||= 1
    end
  end
  at_exit { tp.disable; File.write(File.join(ENV["CALLS_OUT"], "#{Process.pid}-#{rand(1 << 40)}.tsv"), CALLS_SEEN.keys.join("\n")) }
  tp.enable
end
