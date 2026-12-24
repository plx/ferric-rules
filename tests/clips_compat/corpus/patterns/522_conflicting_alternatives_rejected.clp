; A field conflicts if every alternative does.
(defrule bad
  (r 1&2|a&~a)
  =>
  (printout t "bad" crlf))
