; An error in the test of a multifield fails the shorter lengths as well. One in a
; field after it ends only that split.
(deffunction say (?tag ?x) (printout t ?tag " " ?x crlf) TRUE)
(defrule multifield
  (w $?a&:(say length (length$ ?a))&:(> (nth$ (length$ ?a) ?a) 1) ? $?)
  => (printout t "multifield " ?a crlf))
(defrule single (v $?a ?x&:(say field ?x)&:(> ?x 1) $?) => (printout t "single " ?a ?x crlf))
