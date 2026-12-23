;; Dynamic source writes a scanner notice for each integer it reads and clamps.
;; Level: boundary
;; Covers: source-scanner, integer-overflow, eval, assert-string, build
(defrule evaluate (declare (salience 40)) =>
  (bind ?value (eval "(create$ 99999999999999999999 -99999999999999999999 9223372036854775807)"))
  (printout t "eval " ?value crlf))
(defrule trailing (declare (salience 30)) =>
  (bind ?value (eval "(+ 1 1) 99999999999999999999"))
  (printout t "trailing " ?value crlf))
(defrule add (declare (salience 20)) =>
  (assert-string "(item 9223372036854775808 -9223372036854775808 1st 1e400)")
  (printout t "asserted" crlf))
(defrule show (declare (salience 15)) (item $?fields) =>
  (printout t "item " ?fields crlf))
(defrule construct (declare (salience 10)) =>
  (bind ?built (build "(defrule built (item ?x&:(> ?x -99999999999999999999) $?) => (printout t \"built \" ?x \" \" 99999999999999999999 crlf))"))
  (printout t "build " ?built crlf))
