; Only the first match of a negated or existential pattern decides, and nothing after it
; is tested. When its fact goes, the search goes on behind it.
(deffunction hit (?y ?x) (printout t "[" ?y "/" ?x "]") (> ?y ?x))
(defrule none
  (a ?x) (not (b ?y&:(hit ?y ?x))) => (printout t "none " ?x crlf))
(defrule some
  (c ?x) (exists (b ?y&:(hit ?y ?x))) => (printout t "some " ?x crlf))
