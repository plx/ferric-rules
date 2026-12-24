; assert-string and eval refuse such a fact when they parse it.
(deftemplate item (slot n))
(defglobal ?*a* = (assert (item (n 1))))
(deftemplate pair (slot copy (default ?*a*)) (slot n))
(defrule r =>
  (assert-string "(pair (copy given) (n 1))")
  (printout t "before" crlf)
  (assert-string "(pair (n 2))")
  (printout t "never" crlf))
