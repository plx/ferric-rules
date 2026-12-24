; A constraint has at most one `~`.
(defrule bad
  (u ~~1)
  =>
  (printout t "bad" crlf))
