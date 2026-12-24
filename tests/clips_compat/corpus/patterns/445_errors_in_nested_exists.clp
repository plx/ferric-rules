; An `exists` inside another group stops at its first match, also if two negations
; make it. A later fact is then no error, although its comparison would be one.
(deffacts d (limit 10) (on 1) (on 2) (reading 11))
(defrule last (declare (salience 19))
  (limit ?m) (not (and (on ?) (exists (reading ?v&:(> ?v ?m))))) =>
  (printout t "last" crlf))
(defrule middle (declare (salience 18))
  (limit ?m) (not (and (on ?x) (exists (reading ?v&:(> ?v ?m))) (on ?y&~?x))) =>
  (printout t "middle" crlf))
(defrule first (declare (salience 17))
  (limit ?m) (not (and (exists (reading ?v&:(> ?v ?m))) (on ?))) =>
  (printout t "first" crlf))
(defrule inner (declare (salience 16))
  (limit ?m) (exists (on ?) (exists (reading ?v&:(> ?v ?m)))) =>
  (printout t "inner" crlf))
(defrule twice (declare (salience 15))
  (limit ?m) (exists (exists (reading ?v&:(> ?v ?m)))) =>
  (printout t "twice" crlf))
(defrule none-for-all (declare (salience 14))
  (forall (limit ?m) (not (reading ?v&:(> ?v ?m)))) =>
  (printout t "none for all" crlf))
(defrule deep (declare (salience 13))
  (limit ?m) (not (and (on ?) (not (and (on ?) (exists (reading ?v&:(> ?v ?m)))))))
  => (printout t "deep" crlf))
(defrule tested (declare (salience 12))
  (limit ?m) (not (and (on ?) (exists (reading ?v) (test (> ?v ?m))))) =>
  (printout t "tested" crlf))
