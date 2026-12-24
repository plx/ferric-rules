; Without `do`, the body starts with a call.
(defrule bad
  =>
  (loop-for-count (?i 1 2) ?i))
