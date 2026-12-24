; `&`, `|` and `~` are not symbols, so they name no function.
(defrule bad
  =>
  (printout t (| FALSE TRUE) crlf))
