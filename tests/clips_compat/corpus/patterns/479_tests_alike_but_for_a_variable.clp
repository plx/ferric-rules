; Test CEs that read the same except for the variable that a name stands for. A
; loop over `?f` does not hide the slot `?f:m` of a query member `?f`, but one over
; `?f:m` does. `?f:` is no slot. No two of these rules have a join in common.
(deftemplate t (slot m))
(deffacts d (t (m 1)) (a 2) (b 2 3))
(defrule member
  (a ?f:m)
  (test (any-factp ((?f t)) (progn$ (?f (create$ 1)) (= ?f:m 1))))
  => (printout t "member " ?f:m crlf))
(defrule field
  (a ?f:m)
  (test (any-factp ((?g t)) (progn$ (?f (create$ 1)) (= ?f:m 1))))
  => (printout t "field " ?f:m crlf))
(defrule loop
  (a ?f:m)
  (test (any-factp ((?f t)) (progn$ (?f:m (create$ 3)) (= ?f:m 3))))
  => (printout t "loop " ?f:m crlf))
(defrule member-in-loop
  (a ?f:m)
  (test (progn$ (?f:m (create$ 3)) (any-factp ((?f t)) (= ?f:m 3))))
  => (printout t "member-in-loop " ?f:m crlf))
(defrule field-in-loop
  (a ?f:m)
  (test (progn$ (?f:m (create$ 3)) (any-factp ((?g t)) (= ?f:m 3))))
  => (printout t "field-in-loop " ?f:m crlf))
(defrule position
  (a ?i-index)
  (test (progn$ (?i (create$ 7)) (= ?i-index 1)))
  => (printout t "position " ?i-index crlf))
(defrule field-named-position
  (a ?i-index)
  (test (progn$ (?j (create$ 7)) (= ?i-index 1)))
  => (printout t "field-named-position " ?i-index crlf))
(defrule first-field
  (b ?f: ?)
  (test (any-factp ((?f t)) (= ?f: 2)))
  => (printout t "first-field " ?f: crlf))
(defrule second-field
  (b ? ?g:)
  (test (any-factp ((?g t)) (= ?g: 2)))
  => (printout t "second-field " ?g: crlf))
