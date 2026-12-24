; The query of a wildcard runs for each argument, while the wildcard itself holds
; all of them.
(defmethod q (($?x INTEGER (> ?current-argument 1))) (create$ big ?x))
(defmethod w (?a ($?x (progn (printout t "[" ?current-argument " of " ?x "]") TRUE))) (length$ ?x))
(defrule r (declare (salience 1)) =>
  (printout t (q 5 6) (q) crlf)
  (printout t (w 1 (create$ 2 3) 4) (w 1) crlf))
(defrule s => (printout t (q 5 1) crlf))
